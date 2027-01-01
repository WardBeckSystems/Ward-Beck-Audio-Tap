// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The encrypted signalling of a secure line: SIP (Session Initiation Protocol) over TLS (Transport Layer Security),
//! one connection from the line to its exchange, which carries the registration and the calls both ways.
//!
//! The exchange's certificate is always checked: it must be for the name the operator gave, in date, and signed by an
//! authority that is trusted. Trusted are the public authorities (the list of Mozilla that the webpki-roots crate
//! carries, the same list as CODEC LINK) and those the account names itself (`Security::authorities`), which is how
//! an exchange with a certificate from a private authority is reached. There is no setting that skips the check.
//!
//! Why the line opens the connection itself: the library opens one when none is there, but only with authorities
//! given as text, and so without the public list. A connection that the library opens by itself trusts nobody and
//! fails; the line then opens the next one here.

use rsipstack::sip::{self, Transport};
use rsipstack::transport::tls::{TlsConfig, TlsConnection};
use rsipstack::transaction::endpoint::EndpointInnerRef;
use rsipstack::transport::stream::StreamConnection;
use rsipstack::transport::SipAddr;
use rustls::client::danger::ServerCertVerifier;
use rustls::client::WebPkiServerVerifier;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::CertificateDer;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// The longest that the connection and its handshake may take.
const CONNECT_TIME: Duration = Duration::from_secs(10);

/// What a secure line needs to know its exchange.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Security {
    /// The name that the exchange's certificate must be for: the host as the operator gave it.
    pub server_name: String,
    /// More certificate authorities to trust, as PEM (Privacy-Enhanced Mail) text: for an exchange whose certificate
    /// comes from a private authority. Empty: the public authorities only.
    pub authorities: Vec<u8>,
}

/// The encrypted connection of one line to its exchange.
#[derive(Clone)]
pub(crate) struct Secured {
    endpoint: EndpointInnerRef,
    exchange: SipAddr,
    server_name: String,
    verifier: Arc<dyn ServerCertVerifier>,
    stop: CancellationToken,
}

fn failure(text: String) -> rsipstack::Error {
    rsipstack::Error::Error(text)
}

/// Makes the check of the exchange's certificate: the public authorities and those of the account.
fn verifier(security: &Security) -> rsipstack::Result<Arc<dyn ServerCertVerifier>> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    for certificate in CertificateDer::pem_slice_iter(&security.authorities) {
        let certificate = certificate.map_err(|error| failure(format!("the trusted certificate authorities cannot be read: {error}")))?;
        roots.add(certificate).map_err(|error| failure(format!("a trusted certificate authority is not usable: {error}")))?;
    }
    let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider).build();
    Ok(verifier.map_err(|error| failure(format!("the certificate check cannot be made: {error}")))?)
}

impl Secured {
    pub(crate) fn new(endpoint: EndpointInnerRef, exchange: SocketAddr, security: &Security, stop: CancellationToken) -> rsipstack::Result<Secured> {
        // The library makes its connection settings with the provider of the whole program. Why here: a program that
        // has two of them linked has none chosen, and the first connection would stop the program. An earlier choice stays.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let exchange = SipAddr { r#type: Some(Transport::Tls), addr: exchange.into() };
        Ok(Secured { endpoint, exchange, server_name: security.server_name.clone(), verifier: verifier(security)?, stop })
    }

    /// Gives our end of the connection to the exchange: of the one that is there, or of a new one. An exchange whose
    /// certificate does not pass the check gets no connection, and so no password and no call.
    pub(crate) async fn local_address(&self) -> rsipstack::Result<SipAddr> {
        if let Some(local) = self.endpoint.transport_layer.get_addrs().into_iter().find(|address| address.r#type == Some(Transport::Tls)) {
            return Ok(local);
        }
        let settings = TlsConfig { sni_hostname: Some(self.server_name.clone()), ..Default::default() };
        let connect = TlsConnection::connect(&self.exchange, Some(&settings), Some(self.verifier.clone()), Some(self.stop.child_token()));
        let connection = match tokio::time::timeout(CONNECT_TIME, connect).await {
            Ok(connection) => connection.map_err(|error| failure(format!("TLS to {}: {error}", self.server_name)))?,
            Err(_) => return Err(failure(format!("TLS to {}: no connection in {} seconds", self.server_name, CONNECT_TIME.as_secs()))),
        };
        let local = connection.get_addr().clone();
        self.endpoint.transport_layer.add_connection(connection.into());
        Ok(local)
    }

    /// The address of this line for the exchange to send to: our end of the encrypted connection.
    pub(crate) async fn contact(&self, user: &str) -> rsipstack::Result<sip::Uri> {
        let local = self.local_address().await?;
        Ok(sip::Uri::try_from(format!("sip:{user}@{};transport=tls", local.addr))?)
    }
}

/// True for a request that came over the encrypted connection.
pub(crate) fn came_encrypted(transaction: &rsipstack::transaction::transaction::Transaction) -> bool {
    transaction.connection.as_ref().is_some_and(|connection| connection.get_addr().r#type == Some(Transport::Tls))
}
