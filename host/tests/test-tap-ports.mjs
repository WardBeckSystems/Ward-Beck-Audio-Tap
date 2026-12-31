// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * test-tap-ports.mjs: a free port for every control port of a test Tap (test-tap-ports.txt), so that it never takes
 * the live Tap's (Ember+ :9000, NMOS (Networked Media Open Specifications) :9012-:9014, ST 2138 :9015, RPC (Remote
 * Procedure Call) :9016, OSC (Open Sound Control) :9017, SNMP (Simple Network Management Protocol) UDP (User Datagram
 * Protocol) 161…; Tap #69).
 *
 * Usage:   import { freePort, tapPortEnvironment } from './test-tap-ports.mjs';
 *          `spawn(tap, arguments, { env: { ...process.env, ...(await tapPortEnvironment()), WBS_PORT: String(await freePort()) } })`
 *          tapPortEnvironment({ WBS_RPC_PORT: 12345 }) keeps the ports given and fills in the rest.
 */
import { readFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { createSocket } from 'node:dgram';

/** The variable names, from test-tap-ports.txt. */
export const TAP_PORT_VARIABLES = readFileSync(new URL('./test-tap-ports.txt', import.meta.url), 'utf8')
  .split('\n').map((line) => line.trim()).filter((line) => line && !line.startsWith('#'));

/** A port free on TCP (Transmission Control Protocol), and, when `udp`, on UDP too, for SNMP and OSC; never 8467. */
export async function freePort(udp = false) {
  for (;;) {
    const port = await new Promise((resolve, reject) => {
      const server = createServer();
      server.on('error', reject);
      server.listen(0, '0.0.0.0', () => { const listeningPort = server.address().port; server.close(() => resolve(listeningPort)); });
    });
    if (port === 8467) continue;
    if (!udp) return port;
    const ok = await new Promise((resolve) => {
      const udpSocket = createSocket('udp4');
      udpSocket.on('error', () => resolve(false));
      udpSocket.bind(port, '0.0.0.0', () => udpSocket.close(() => resolve(true)));
    });
    if (ok) return port;
  }
}

/** { WBS_EMBER_PORT: '…', … }: every variable of test-tap-ports.txt on a free port (those in `given` kept). */
export async function tapPortEnvironment(given = {}) {
  const environment = {};
  for (const variableName of TAP_PORT_VARIABLES) {
    environment[variableName] = String(given[variableName] ?? await freePort(variableName === 'WBS_SNMP_PORT' || variableName === 'WBS_OSC_PORT'));
  }
  return environment;
}
