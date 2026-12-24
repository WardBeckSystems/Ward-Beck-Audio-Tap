// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
// COMPANIONS: runs one plugin of module API (Application Programming Interface) 2 with the published wrapper of Bitfocus
// (`InstanceWrapper` of `@companion-module/host`, MIT), and speaks to manager.mjs in the messages of module API 1.
//
// Why: one protocol in manager.mjs for both. A plugin of module API 1 starts itself and needs no file like this one.

import { pathToFileURL } from 'node:url';
import { InstanceWrapper, registerLoggingSink } from '@companion-module/host';

const environment = { ...process.env };
let nextCall = 1;
const waiting = new Map();
const report = (name, payload) => process.send({ direction: 'call', name, payload: JSON.stringify(payload) });

registerLoggingSink((source, level, message) => report('log-message', { level, message: `${source ?? ''} ${message}` }));

const nothing = () => {};
const host = {
  setStatus: (status, message) => report('set-status', { status, message }),
  setActionDefinitions: (actions) => report('setActionDefinitions', { actions }),
  setVariableDefinitions: (variables, newValues) => report('setVariableDefinitions', { variables, newValues }),
  setVariableValues: (newValues) => report('setVariableValues', { newValues }),
  'saveConfig': (settings, secrets) => report('saveConfig', { 'config': settings, secrets }),
  sendOSC: (hostName, port, path, values) => report('send-osc', { host: hostName, port, path, args: values }),
  // not offered by the XTM (Ward-Beck XTM console) rack yet
  setFeedbackDefinitions: nothing, updateFeedbackValues: nothing, setPresetDefinitions: nothing, setCompositeElementDefinitions: nothing,
  reportUntrustedCertificate: nothing, recordAction: nothing, setCustomVariable: nothing, updateConfigPanel: nothing,
  sharedUdpSocketJoin: async () => { throw new Error('a shared UDP (User Datagram Protocol) socket is not offered yet'); },
  sharedUdpSocketLeave: async () => {},
  sharedUdpSocketSend: async () => {},
};

let instance;
let fields = [];
const calls = {
  async 'init'(message) {
    const plugin = await import(pathToFileURL(environment.MODULE_ENTRYPOINT).href);
    const factory = typeof plugin === 'function' ? plugin : plugin.default;
    instance = new InstanceWrapper(environment.CONNECTION_ID, host, factory, plugin.UpgradeScripts ?? [], plugin.ConfigFields ?? null, environment.MODULE_API_VERSION);
    const answer = await instance.init(message);
    fields = answer.staticConfigFields ?? [];
    return answer;
  },
  async 'getConfigFields'() { return { fields: fields.length ? fields : await instance.getConfigFields() }; },
  async 'updateConfigAndLabel'(message) { await instance.configUpdateAndLabel(message.label, message.config, message.secrets); },
  async executeAction(message) { return instance.executeAction(message.action, message.surfaceId); },
  async destroy() { await instance.destroy(); },
};

process.on('message', async (message) => {
  if (message.direction === 'response') { waiting.get(message.callbackId)?.(); waiting.delete(message.callbackId); return; }
  try {
    const answer = await calls[message.name](JSON.parse(message.payload));
    process.send({ direction: 'response', callbackId: message.callbackId, success: true, payload: JSON.stringify(answer ?? {}) });
  } catch (error) {
    process.send({ direction: 'response', callbackId: message.callbackId, success: false, payload: JSON.stringify({ message: error.message }) });
  }
});

waiting.set(nextCall, nothing);
process.send({ direction: 'call', name: 'register', payload: '{}', callbackId: nextCall++ });
