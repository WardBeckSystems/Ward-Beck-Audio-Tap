// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// COMPANIONS: the guard of a plugin process. Node loads it before the plugin (`--import`, manager.mjs). A plugin
// may not open a TCP (Transmission Control Protocol) connection to the Audio Tap that runs it.
//
// Why: a plugin sends its commands to the address that a page typed in its settings, from this computer and with no
// Origin. The Tap would take such a request for one of a program of this computer, which needs no confirmation on the
// Tap (host/src/confirm.rs). A plugin has no reason to call the Tap: the Tap calls the plugin.
//
// The rule, for the ports that the Tap serves (WBS_COMPANIONS_REFUSED_PORTS, a comma list from the Tap; without it the
// Tap port and the panel ports as they are installed):
// - an IPv4 address of another computer passes (a second Tap on the network is a device like any other);
// - an address of this computer is refused: loopback, the address of no host (0.x.x.x), each of its adapters;
// - everything that is not a plain IPv4 address is refused (a name, an IPv6 address, a number in another form),
//   because what it leads to is known only after the connection.
// Every other port is as before.

import net from 'node:net';
import { networkInterfaces } from 'node:os';

/** The Tap port and the panel ports of an installed Tap (host/src/panels.rs): 8467, 7881 to 7888, 7891 to 7898. */
const INSTALLED_PORTS = [8467, ...[7880, 7890].flatMap((base) => [1, 2, 3, 4, 5, 6, 7, 8].map((number) => base + number))].join(',');
const refusedPorts = new Set((process.env.WBS_COMPANIONS_REFUSED_PORTS || INSTALLED_PORTS).split(',').map(Number).filter((port) => port > 0));
const connectOfNode = net.Socket.prototype.connect;

/** Gives the port and the host that the parameters of `connect` name, as Node reads them; a pipe has no port. */
export function destinationOf(parameters) {
  // net.connect() passes its parameters, already read, as one list
  const first = Array.isArray(parameters[0]) ? parameters[0][0] : parameters[0];
  if (first !== null && typeof first === 'object') {
    return first.path ? {} : { port: Number(first.port), host: first.host ?? 'localhost' };
  }
  if (typeof first === 'string' && !(Number(first) >= 0)) return {};
  return { port: Number(first), host: typeof parameters[1] === 'string' ? parameters[1] : 'localhost' };
}

/** Tells if `host` is a plain IPv4 address of another computer. */
export function addressOfAnotherComputer(host) {
  if (net.isIPv4(host) === false) return false;
  if (host.startsWith('127.') || host.startsWith('0.')) return false;
  const own = Object.values(networkInterfaces()).flat().map((adapter) => adapter.address);
  return !own.includes(host);
}

/** Tells if a connection to `host` and `port` is refused. */
export function refused(port, host, ports = refusedPorts) {
  return ports.has(port) && !addressOfAnotherComputer(String(host));
}

net.Socket.prototype.connect = function connect(...parameters) {
  const { port, host } = destinationOf(parameters);
  if (port !== undefined && refused(port, host)) {
    const error = new Error(`a plugin may not call the Audio Tap that runs it (${host}:${port})`);
    error.code = 'EACCES';
    // as a connection that fails: the plugin hears it as an error of its socket, not as a fault in its own code
    process.nextTick(() => this.destroy(error));
    return this;
  }
  return connectOfNode.apply(this, parameters);
};
