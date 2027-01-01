// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The line itself: registration, the one call, the callers who wait for it, and the orders of the operator.

use crate::audio::{self, Audio};
use crate::codec::{Codec, OFFERED};
use crate::protection::MasterKey;
use crate::session::{self, Protection};
use crate::signalling::{came_encrypted, Secured};
pub use crate::signalling::Security;
use rsipstack::dialog::authenticate::Credential;
use rsipstack::dialog::dialog::{Dialog, DialogState, TransactionHandle};
use rsipstack::dialog::dialog_layer::DialogLayer;
use rsipstack::dialog::invitation::InviteOption;
use rsipstack::dialog::invite_dialog::InviteDialog;
use rsipstack::dialog::registration::Registration;
use rsipstack::dialog::DialogId;
use rsipstack::sip::{self, prelude::HeadersExt, Header, Method, StatusCode};
use rsipstack::transaction::transaction::Transaction;
use rsipstack::transport::{udp::UdpConnection, TransportLayer};
use rsipstack::EndpointBuilder;
use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UdpSocket;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// The account of a line on an exchange, and its limits.
#[derive(Clone)]
pub struct Account {
    pub exchange: SocketAddr,
    pub user: String,
    pub password: String,
    /// How long one registration lasts; it is renewed before that.
    pub registration_seconds: u32,
    /// Answer a caller without the operator.
    pub answer_by_itself: bool,
    /// The longest one call may last.
    pub longest_call: Duration,
    /// Some: a secure line. Its signalling goes over TLS (Transport Layer Security) with the exchange's certificate
    /// checked (signalling.rs), its audio is encrypted (protection.rs), and it makes and takes no plain call.
    /// None: all is plain, as before.
    pub security: Option<Security>,
}

/// An order to the line.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Dial(String),
    Answer,
    HangUp,
    /// Answer callers without the operator, or not. It changes no call that is there.
    AnswerByItself(bool),
}

/// The most callers who wait behind the one call; the next one gets busy.
pub const QUEUE: usize = 3;

/// What the line tells its owner.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Registered,
    RegistrationFailed(String),
    Ringing { caller: String },
    /// The callers who wait, the next one first; empty: none.
    Waiting { callers: Vec<String> },
    /// The call has audio; again when the far side changes the codec.
    Connected { codec: Codec },
    Ended(String),
}

/// A running line. Dropping it stops the line.
pub struct Line {
    pub commands: UnboundedSender<Command>,
    pub events: UnboundedReceiver<Event>,
    stop: CancellationToken,
}

impl Drop for Line {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

/// Gives the audio of each new call, told the sample rate of the call's codec.
pub type AudioSource = Box<dyn FnMut(u32) -> Box<dyn Audio> + Send>;

/// True for a number that can be dialled: digits, * and #, with + first at most.
fn can_dial(number: &str) -> bool {
    let digits = number.strip_prefix('+').unwrap_or(number);
    !digits.is_empty() && number.len() <= 32 && digits.chars().all(|character| character.is_ascii_digit() || "*#".contains(character))
}

/// The one call of the line. Dropping it stops its audio, its time limit and an unanswered dial.
struct Call {
    dialog: InviteDialog,
    socket: Arc<UdpSocket>,
    /// What the caller offered (incoming calls only).
    offer: Option<session::Remote>,
    connected: bool,
    /// The From header of an incoming call.
    caller: String,
    tasks: Vec<JoinHandle<()>>,
    /// The audio of a connected call: where it goes, and its task.
    media: Option<(session::Remote, JoinHandle<()>)>,
    /// The number of our last description of this call.
    version: u32,
    /// The key of the audio that we send, on a secure line.
    key: Option<MasterKey>,
}

impl Drop for Call {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
        if let Some((_, task)) = &self.media {
            task.abort();
        }
    }
}

struct Worker {
    account: Account,
    local: IpAddr,
    dialogs: Arc<DialogLayer>,
    contact: sip::Uri,
    /// The encrypted connection to the exchange, on a secure line.
    secured: Option<Secured>,
    states: rsipstack::dialog::dialog::DialogStateSender,
    events: UnboundedSender<Event>,
    audio: AudioSource,
    call: Option<Call>,
    /// Callers who ring behind the call: they are not answered until their turn.
    waiting: VecDeque<Call>,
    /// Tells the worker that the call of this identity has lasted too long, or that its dial failed.
    ended: UnboundedSender<(DialogId, String)>,
}

impl Line {
    /// Opens the sockets and starts the line.
    pub async fn start(account: Account, audio: AudioSource) -> rsipstack::Result<Line> {
        // the local address that routes to the exchange
        let probe = std::net::UdpSocket::bind("0.0.0.0:0")?;
        probe.connect(account.exchange)?;
        let local = probe.local_addr()?.ip();
        drop(probe);

        let stop = CancellationToken::new();
        let transport = TransportLayer::new(stop.child_token());
        let exchange = account.exchange.ip();
        transport.set_whitelist(move |address: IpAddr| async move { address == exchange });
        let connection = UdpConnection::create_connection(SocketAddr::new(local, 0), None, Some(stop.child_token())).await?;
        let address = connection.get_addr().addr.clone();
        transport.add_transport(connection.into());
        let endpoint = EndpointBuilder::new()
            .with_user_agent("Ward-Beck telephone line")
            .with_cancel_token(stop.clone())
            .with_transport_layer(transport)
            .build();
        let mut incoming = endpoint.incoming_transactions()?;
        let dialogs = Arc::new(DialogLayer::new(endpoint.inner.clone()));
        let (states, mut state_changes) = dialogs.new_dialog_state_channel();
        let contact = sip::Uri::try_from(format!("sip:{}@{}", account.user, address))?;

        let secured = match &account.security {
            Some(security) => Some(Secured::new(endpoint.inner.clone(), account.exchange, security, stop.clone())?),
            None => None,
        };

        let (commands, mut orders) = unbounded_channel();
        let (events, event_receiver) = unbounded_channel();
        let (ended, mut endings) = unbounded_channel();

        let registration = Registration::new(endpoint.inner.clone(), Some(Credential {
            username: account.user.clone(),
            password: account.password.clone(),
            ..Default::default()
        }));
        tokio::spawn(register(registration, account.clone(), secured.clone(), events.clone(), stop.clone()));

        let mut worker = Worker { account, local, dialogs, contact, secured, states, events, audio, call: None, waiting: VecDeque::new(), ended };
        let stopped = stop.clone();
        tokio::spawn(async move {
            let serve = endpoint.inner.clone();
            tokio::spawn(async move { serve.serve().await });
            loop {
                tokio::select! {
                    _ = stopped.cancelled() => break,
                    Some(transaction) = incoming.recv() => worker.request(transaction).await,
                    Some(state) = state_changes.recv() => worker.state(state).await,
                    Some(order) = orders.recv() => worker.order(order).await,
                    Some((identity, reason)) = endings.recv() => worker.end_if(&identity, reason).await,
                }
            }
        });
        Ok(Line { commands, events: event_receiver, stop })
    }
}

/// Registers, renews before the time runs out, and tries again after a failure, for as long as the line runs.
async fn register(mut registration: Registration, account: Account, secured: Option<Secured>, events: UnboundedSender<Event>, stop: CancellationToken) {
    let server = match sip::Uri::try_from(format!("sip:{}{}", account.exchange, transport_of(&account))) {
        Ok(server) => server,
        Err(error) => {
            let _ = events.send(Event::RegistrationFailed(error.to_string()));
            return;
        }
    };
    loop {
        let result = tokio::select! {
            _ = stop.cancelled() => return,
            result = register_once(&mut registration, &server, &account, secured.as_ref()) => result,
        };
        let (event, wait) = match result {
            Ok(response) if response.status_code == StatusCode::OK => {
                // renewed at half the time granted, so that one lost renewal does not drop the line
                (Event::Registered, Duration::from_secs(u64::from(registration.expires().max(10) / 2)))
            }
            Ok(response) => (Event::RegistrationFailed(response.status_code.to_string()), Duration::from_secs(10)),
            Err(error) => (Event::RegistrationFailed(error.to_string()), Duration::from_secs(5)),
        };
        let _ = events.send(event);
        tokio::select! {
            _ = stop.cancelled() => return,
            _ = tokio::time::sleep(wait) => {}
        }
    }
}

/// One registration. A secure line first has its encrypted connection, and names our end of it as its address.
async fn register_once(registration: &mut Registration, server: &sip::Uri, account: &Account, secured: Option<&Secured>) -> rsipstack::Result<sip::Response> {
    if let Some(secured) = secured {
        let uri = secured.contact(&account.user).await?;
        registration.contact = Some(sip::typed::Contact { display_name: None, uri, params: Vec::new() });
    }
    registration.register(server.clone(), Some(account.registration_seconds)).await
}

/// What follows the exchange's address in the addresses of a secure line: the encrypted transport.
fn transport_of(account: &Account) -> &'static str {
    if account.security.is_some() { ";transport=tls" } else { "" }
}

fn session_header() -> Vec<Header> {
    vec![Header::ContentType("application/sdp".into())]
}

impl Worker {
    /// A request from the exchange: a new call, something within the call, or a question.
    async fn request(&mut self, mut transaction: Transaction) {
        // A secure line hears its exchange on the encrypted connection only: a plain packet is not answered.
        if self.secured.is_some() && !came_encrypted(&transaction) {
            return;
        }
        let inside = transaction.original.to_header().ok().and_then(|to| to.tag().ok().flatten()).is_some();
        if inside {
            match self.dialogs.match_dialog(&transaction) {
                Some(Dialog::Invite(mut dialog)) => {
                    tokio::spawn(async move { dialog.handle(&mut transaction).await });
                }
                _ => {
                    if transaction.original.method != Method::Ack {
                        let _ = transaction.reply(StatusCode::CallTransactionDoesNotExist).await;
                    }
                }
            }
            return;
        }
        match transaction.original.method {
            Method::Invite => self.ring(transaction).await,
            Method::Options => {
                let _ = transaction.reply(StatusCode::OK).await;
            }
            Method::Ack | Method::Cancel => {}
            _ => {
                let _ = transaction.reply(StatusCode::MethodNotAllowed).await;
            }
        }
    }

    async fn ring(&mut self, mut transaction: Transaction) {
        if self.call.is_some() && self.waiting.len() >= QUEUE {
            let _ = transaction.reply(StatusCode::BusyHere).await;
            return;
        }
        // a secure line refuses a caller whose audio would be plain
        let Some(offer) = session::read_offer(&transaction.original.body, self.secured.is_some()) else {
            let _ = transaction.reply(StatusCode::NotAcceptableHere).await;
            return;
        };
        let caller = transaction.original.from_header().map(|from| from.value().to_string()).unwrap_or_default();
        let socket = match UdpSocket::bind(SocketAddr::new(self.local, 0)).await {
            Ok(socket) => Arc::new(socket),
            Err(_) => {
                let _ = transaction.reply(StatusCode::ServerInternalError).await;
                return;
            }
        };
        let (Ok(contact), Ok(key)) = (self.contact().await, self.new_key()) else {
            let _ = transaction.reply(StatusCode::ServerInternalError).await;
            return;
        };
        let Ok(dialog) = self.dialogs.get_or_create_server_invite(&transaction, self.states.clone(), None, Some(contact)) else {
            let _ = transaction.reply(StatusCode::ServerInternalError).await;
            return;
        };
        let _ = dialog.ringing(None, None);
        let mut handled = dialog.clone();
        tokio::spawn(async move { handled.handle(&mut transaction).await });
        let call = Call { dialog, socket, offer: Some(offer), connected: false, caller, tasks: Vec::new(), media: None, version: 1, key };
        if self.call.is_some() {
            self.waiting.push_back(call);
            self.tell_waiting();
        } else {
            self.present(call);
            if self.account.answer_by_itself {
                self.answer().await;
            }
        }
    }

    /// The address of this line for the exchange to send to.
    async fn contact(&mut self) -> rsipstack::Result<sip::Uri> {
        match &self.secured {
            Some(secured) => secured.contact(&self.account.user).await,
            None => Ok(self.contact.clone()),
        }
    }

    /// The key of the audio that a new call sends: one on a secure line, none on a plain line.
    fn new_key(&self) -> rsipstack::Result<Option<MasterKey>> {
        if self.secured.is_none() {
            return Ok(None);
        }
        MasterKey::random().map(Some).ok_or(rsipstack::Error::Error("the system gives no random bytes for a key".into()))
    }

    /// Makes this incoming call the call of the line.
    fn present(&mut self, call: Call) {
        let caller = call.caller.clone();
        self.call = Some(call);
        let _ = self.events.send(Event::Ringing { caller });
    }

    fn tell_waiting(&self) {
        let _ = self.events.send(Event::Waiting { callers: self.waiting.iter().map(|call| call.caller.clone()).collect() });
    }

    /// When the line is free, the caller who has waited longest rings on it.
    async fn next_caller(&mut self) {
        if self.call.is_some() {
            return;
        }
        let Some(call) = self.waiting.pop_front() else { return };
        self.tell_waiting();
        self.present(call);
        if self.account.answer_by_itself {
            self.answer().await;
        }
    }

    async fn order(&mut self, order: Command) {
        match order {
            Command::Dial(number) => self.dial(number).await,
            Command::Answer => self.answer().await,
            Command::HangUp => self.hang_up("hung up".into()).await,
            Command::AnswerByItself(answer) => self.account.answer_by_itself = answer,
        }
    }

    async fn answer(&mut self) {
        let Some(call) = self.call.as_mut().filter(|call| !call.connected) else { return };
        let Some(offer) = call.offer else { return };
        let Ok(local) = call.socket.local_addr() else { return };
        let body = session::describe(local, &[offer.codec], ours(call.key, &offer)).into_bytes();
        if call.dialog.accept(Some(session_header()), Some(body)).is_ok() {
            self.connect(offer);
        }
    }

    async fn dial(&mut self, number: String) {
        if self.call.is_some() || !can_dial(&number) {
            let _ = self.events.send(Event::Ended(if self.call.is_some() { "the line is in use" } else { "not a number" }.into()));
            return;
        }
        match self.invite(&number).await {
            Ok(call) => self.call = Some(call),
            Err(error) => {
                let _ = self.events.send(Event::Ended(error.to_string()));
            }
        }
    }

    async fn invite(&mut self, number: &str) -> rsipstack::Result<Call> {
        let socket = Arc::new(UdpSocket::bind(SocketAddr::new(self.local, 0)).await?);
        let key = self.new_key()?;
        let option = InviteOption {
            caller: sip::Uri::try_from(format!("sip:{}@{}", self.account.user, self.account.exchange))?,
            // # is not allowed in the user part of an address: it goes escaped
            callee: sip::Uri::try_from(format!("sip:{}@{}{}", number.replace('#', "%23"), self.account.exchange, transport_of(&self.account)))?,
            contact: self.contact().await?,
            content_type: Some("application/sdp".into()),
            offer: Some(session::describe(socket.local_addr()?, &OFFERED, key.map(|key| Protection { tag: 1, key })).into_bytes()),
            credential: Some(Credential {
                username: self.account.user.clone(),
                password: self.account.password.clone(),
                ..Default::default()
            }),
            ..Default::default()
        };
        // the answer reaches the worker as a state change; this task only reports a dial that fails
        let (dialog, invite) = self.dialogs.do_invite_future(option, self.states.clone())?;
        let (identity, ended) = (dialog.id(), self.ended.clone());
        let task = tokio::spawn(async move {
            let reason = match invite.await {
                Ok((_, Some(response))) if response.status_code.kind() == sip::StatusCodeKind::Successful => return,
                Ok((_, Some(response))) => response.status_code.to_string(),
                Ok((_, None)) => "no answer".into(),
                Err(error) => error.to_string(),
            };
            let _ = ended.send((identity, reason));
        });
        Ok(Call { dialog, socket, offer: None, connected: false, caller: String::new(), tasks: vec![task], media: None, version: 1, key })
    }

    /// Starts the audio and the time limit of the call.
    fn connect(&mut self, remote: session::Remote) {
        let Some(call) = self.call.as_mut() else { return };
        call.connected = true;
        self.play(remote);
        let Some(call) = self.call.as_mut() else { return };
        let (identity, ended, longest) = (call.dialog.id(), self.ended.clone(), self.account.longest_call);
        call.tasks.push(tokio::spawn(async move {
            tokio::time::sleep(longest).await;
            let _ = ended.send((identity, "the longest call time is over".into()));
        }));
        let _ = self.events.send(Event::Connected { codec: remote.codec });
    }

    /// Starts the audio of the call to and from `remote`, in place of the audio that it has.
    fn play(&mut self, remote: session::Remote) {
        let Some(call) = self.call.as_mut() else { return };
        if let Some((_, task)) = call.media.take() {
            task.abort();
        }
        let task = tokio::spawn(audio::run(call.socket.clone(), remote, (self.audio)(remote.codec.sample_rate()), call.key));
        call.media = Some((remote, task));
    }

    /// The far side asks for a change of a connected call: another address (an exchange that lets the two telephones talk
    /// directly), another codec, or hold. A request with no description only asks whether the call is still there.
    async fn change(&mut self, identity: &DialogId, request: sip::Request, handle: TransactionHandle) {
        let call = self.call.as_mut().filter(|call| call.connected && same_call(&call.dialog.id(), identity));
        let Some((call, now)) = call.and_then(|call| call.media.as_ref().map(|(remote, _)| *remote).map(|now| (call, now))) else {
            let _ = handle.reply(StatusCode::NotAcceptableHere).await;
            return;
        };
        if request.body.is_empty() && request.method == Method::Update {
            let _ = handle.reply(StatusCode::OK).await;
            return;
        }
        // An INVITE with no description asks for ours: the call as it is.
        // a secure call stays encrypted: a change to a plain stream is refused, and the call goes on as it was
        let remote = if request.body.is_empty() { Some(now) } else { session::read_change(&request.body, now.codec, call.key.is_some()) };
        let (Some(remote), Ok(local)) = (remote, call.socket.local_addr()) else {
            // refused: the call goes on as it was
            let _ = handle.reply(StatusCode::NotAcceptableHere).await;
            return;
        };
        call.version += 1;
        let body = session::describe_again(local, &[remote.codec], call.version, session::answer_direction(&request.body), ours(call.key, &remote));
        if handle.respond(StatusCode::OK, Some(session_header()), Some(body.into_bytes())).await.is_ok() && remote != now {
            self.play(remote);
            if remote.codec != now.codec {
                let _ = self.events.send(Event::Connected { codec: remote.codec });
            }
        }
    }

    /// A change of a call: the far side answered, or the call is over.
    async fn state(&mut self, state: DialogState) {
        match state {
            DialogState::Confirmed(identity, response) => {
                let ours = self.call.as_ref().is_some_and(|call| !call.connected && call.offer.is_none() && same_call(&call.dialog.id(), &identity));
                if ours {
                    let secure = self.secured.is_some();
                    match session::read(&response.body, secure) {
                        Some(remote) => self.connect(remote),
                        None => {
                            let reason = if secure { NO_ENCRYPTED_ANSWER } else { "the answer has no Opus, G.722 or G.711 audio" };
                            let _ = self.ended.send((identity, reason.into()));
                        }
                    }
                }
            }
            DialogState::Terminated(identity, reason) => {
                self.dialogs.remove_dialog(&identity);
                if self.call.as_ref().is_some_and(|call| same_call(&call.dialog.id(), &identity)) {
                    self.call = None;
                    let _ = self.events.send(Event::Ended(format!("{reason:?}")));
                    self.next_caller().await;
                } else if let Some(place) = self.waiting.iter().position(|call| same_call(&call.dialog.id(), &identity)) {
                    // a caller who waited gave up
                    self.waiting.remove(place);
                    self.tell_waiting();
                }
            }
            DialogState::Updated(identity, request, handle) => self.change(&identity, request, handle).await,
            _ => {}
        }
    }

    async fn end_if(&mut self, identity: &DialogId, reason: String) {
        if self.call.as_ref().is_some_and(|call| same_call(&call.dialog.id(), identity)) {
            self.hang_up(reason).await;
        }
    }

    /// Ends the call, whatever its state: refuses a ringing one, cancels a dial, or says goodbye.
    async fn hang_up(&mut self, reason: String) {
        let Some(call) = self.call.take() else { return };
        if call.offer.is_some() && !call.connected {
            let _ = call.dialog.reject(Some(StatusCode::Decline), None);
        } else {
            // in its own task: an exchange that does not reply must not hold the line
            let dialog = call.dialog.clone();
            tokio::spawn(async move { dialog.hangup().await });
        }
        let _ = self.events.send(Event::Ended(reason));
        // boxed: answering the next caller by itself comes back through here if that call cannot start
        Box::pin(self.next_caller()).await;
    }
}

/// Why a secure line ends a call that the far side answered: it never goes on plain.
pub const NO_ENCRYPTED_ANSWER: &str = "the answer has no encrypted Opus, G.722 or G.711 audio: a secure line makes no plain call";

/// Our key in a description that answers `remote`: with the number of the far side's key line. None on a plain call.
fn ours(key: Option<MasterKey>, remote: &session::Remote) -> Option<Protection> {
    key.zip(remote.protection).map(|(key, theirs)| Protection { tag: theirs.tag, key })
}

/// The same call: the far tag of a dial is filled in only once the far side replies.
fn same_call(first: &DialogId, second: &DialogId) -> bool {
    first.call_id == second.call_id && first.local_tag == second.local_tag
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_telephone_numbers_are_dialled() {
        for number in ["101", "+14165550100", "*98", "12#"] {
            assert!(can_dial(number), "{number}");
        }
        for number in ["", "+", "1+1", "bob", "101@elsewhere", "1;transport=tcp", "123456789012345678901234567890123"] {
            assert!(!can_dial(number), "{number}");
        }
    }
}
