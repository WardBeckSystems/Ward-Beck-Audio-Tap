// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
/**
 * test-tap-ports.mjs: a free port for every control port of a test Tap (test-tap-ports.txt), so that it never takes
 * the live Tap's (Ember+ :9000, NMOS :9012-:9014, ST 2138 :9015, RPC :9016, OSC :9017, SNMP UDP 161…; Tap #69).
 *
 * Usage:   import { freePort, tapPortEnv } from './test-tap-ports.mjs';
 *          spawn(tap, args, { env: { ...process.env, ...(await tapPortEnv()), WBS_PORT: String(await freePort()), … } });
 *          tapPortEnv({ WBS_RPC_PORT: 12345 }) keeps the ports given and fills in the rest.
 */
import { readFileSync } from 'node:fs';
import { createServer } from 'node:net';
import { createSocket } from 'node:dgram';

/** The variable names, from test-tap-ports.txt. */
export const TAP_PORT_VARS = readFileSync(new URL('./test-tap-ports.txt', import.meta.url), 'utf8')
  .split('\n').map((l) => l.trim()).filter((l) => l && !l.startsWith('#'));

/** A port free on TCP (and, when `udp`, on UDP too, for SNMP and OSC), never 8467. */
export async function freePort(udp = false) {
  for (;;) {
    const port = await new Promise((res, rej) => { const s = createServer(); s.on('error', rej); s.listen(0, '0.0.0.0', () => { const p = s.address().port; s.close(() => res(p)); }); });
    if (port === 8467) continue;
    if (!udp) return port;
    const ok = await new Promise((res) => { const u = createSocket('udp4'); u.on('error', () => res(false)); u.bind(port, '0.0.0.0', () => u.close(() => res(true))); });
    if (ok) return port;
  }
}

/** { WBS_EMBER_PORT: '…', … }: every variable of test-tap-ports.txt on a free port (those in `given` kept). */
export async function tapPortEnv(given = {}) {
  const env = {};
  for (const v of TAP_PORT_VARS) env[v] = String(given[v] ?? await freePort(v === 'WBS_SNMP_PORT' || v === 'WBS_OSC_PORT'));
  return env;
}
