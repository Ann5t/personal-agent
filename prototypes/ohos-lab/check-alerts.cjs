// Run the actual ArkTS control logic against a simulated OS, without a device.
// This exercises lifecycle ordering. It cannot validate system dialogs or delivery.
const assert = require('node:assert/strict');
const path = require('node:path');
const fs = require('node:fs');
const sdk = process.env.DEVECO_SDK_HOME || 'C:/Program Files/Huawei/DevEco Studio/sdk';
const ts = require(path.join(sdk,'default/openharmony/ets/build-tools/ets-loader/node_modules/typescript'));
const source = fs.readFileSync(path.join(__dirname,'entry/src/main/ets/entryability/Alerts.ets'),'utf8');
const code = ts.transpileModule(source, {
  compilerOptions: { target: ts.ScriptTarget.ES2020, module: ts.ModuleKind.CommonJS }
}).outputText;
const first = 'a'.repeat(32);
const storage = new Map(), sent = [], received = [], cancelled = [];
const prefs = {
  hasSync: k => storage.has(k), putSync: (k,v) => storage.set(k,v),
  getSync: (k,d) => storage.get(k) ?? d, deleteSync: k => storage.delete(k), flush: async () => {}
};
let listener, granted = false, prompt = 0, settings = 0, offline = false, fail = false;
let tokenCalls=0, updateToken=null, settleToken=null;
const kits = {
  '@kit.PushKit':{pushService:{
    on: (_type, _ability, callback)=>{updateToken=callback},
    off: ()=>{updateToken=null},
    getToken:async()=>{tokenCalls++;return new Promise(resolve=>settleToken=resolve)}
  }},
  '@kit.ArkData': { preferences: { getPreferencesSync: (_, options) => {
    assert.equal(options.name,'system_alerts_test-preview');
    return prefs;
  } } },
  '@kit.ArkTS': { util: { generateRandomUUID: require('node:crypto').randomUUID } },
  '@kit.AbilityKit': { wantAgent: { OperationType: {}, WantAgentFlags: {}, getWantAgent: async x => x } },
  '@kit.NotificationKit': { notificationManager: {
    SlotType: { SERVICE_INFORMATION: 2, CONTENT_INFORMATION: 3 },
    ContentType: {}, isNotificationEnabled: async () => granted,
    requestEnableNotification: async () => { prompt++; throw Error('declined'); },
    openNotificationSettings: async () => { settings++; granted = true; },
    cancel: async id => cancelled.push(id),
    publish: async card => { if (fail) throw Error('system unavailable'); sent.push(card); }
  } },
  'libpachat.so': { default: {
    preview: () => 'test-preview',
    bindApp: dir => dir === '/app' ? 1 : -1,
    watchAlerts: cb => { listener = cb; return offline ? 0 : 1; }, stopAlerts: () => {},
    alertState: message => received.push(JSON.parse(message))
  } }
};
const exportsForHost = {};
const errors = [];
new Function('require','exports','console',code)(name => kits[name],exportsForHost,{ error: s => errors.push(s) });
const make = () => new exportsForHost.Alerts({ filesDir: '/app', abilityInfo: { bundleName: 'test', name: 'main' } });
let app = make();
async function event(event,extra = {}) {
  listener(JSON.stringify({event,profile:first,...extra}));
  await app.pending;
}
async function run() {
  app.foreground(true);
  await event('connected');
  assert.equal(prompt,0);
  app.loaded(true);
  await app.pending;
  assert.equal(prompt,1);
  assert.equal(received.at(-1).enabled,false);
  await event('connected');
  assert.equal(prompt,1);
  app.stop();
  app = make();
  app.loaded(true);
  app.foreground(true);
  await event('connected');
  assert.equal(prompt,1);
  assert.equal(settings,0);
  await event('toggle');
  assert.equal(settings,1);
  assert.equal(received.at(-1).enabled,true);
  app.foreground(false);
  const msg = { kind:'complete', messageId:'f'.repeat(32), target:'2', sequence:'9007199254740993', body:'私密内容' };
  await event('attention',{...msg,profile:undefined});
  assert.equal(sent.length,0);
  await event('attention',msg);
  assert.equal(sent.length,1);
  assert.equal(sent[0].notificationSlotType,2);
  assert.equal(sent[0].appMessageId,msg.messageId);
  assert.ok(!JSON.stringify(sent[0]).includes('私密内容'));
  assert.deepEqual(received.at(-1),{ event:'received',profile:first,sequence:msg.sequence });
  await event('attention',msg);
  assert.equal(sent.length,1);
  app.open({parameters:{paNotice:'wrong'}});
  assert.ok(!received.some(x=>x.event==='open'));
  const want = sent[0].wantAgent.wants[0];
  app.stop();
  app = make();
  app.open(want);
  await app.pending;
  assert.deepEqual(received.at(-1),{event:'open',profile:first,sequence:msg.sequence,target:'2'});
  assert.deepEqual(cancelled,[301]);
  app.open(want);
  assert.equal(received.filter(x=>x.event==='open').length,1);
  await event('attention',{...msg,sequence:'11',kind:'discovery'});
  assert.equal(sent.at(-1).notificationSlotType,3);
  await event('attention',{...msg,sequence:'12',kind:'failed'});
  assert.equal(sent.at(-1).notificationSlotType,2);
  // The same sequence on a restored server must create its own card.
  const staleWant = sent.at(-1).wantAgent.wants[0];
  const restored = 'b'.repeat(32);
  await event('connected', {profile:restored});
  const before = sent.length;
  await event('attention', {...msg, sequence:'12', profile:restored});
  assert.equal(sent.length,before+1);
  assert.deepEqual(received.at(-1),{event:'received',profile:restored,sequence:'12'});
  await event('clear', {profile:first});
  await event('attention', {...msg, profile:first});
  app.open(staleWant);
  await app.pending;
  assert.equal(sent.length,before+1);
  assert.equal(storage.get('profile'),restored);
  assert.equal(received.filter(x=>x.event==='open').length,1);
  app.open(sent.at(-1).wantAgent.wants[0]);
  await app.pending;
  assert.deepEqual(received.at(-1),{event:'open',profile:restored,target:'2',sequence:'12'});
  await event('connected', {profile:first});
  fail = true;
  await event('attention',{...msg,sequence:'13'});
  assert.equal(errors.length,1);
  assert.ok(!received.some(x=>x.event==='received' && x.sequence==='13'));
  granted = false;
  app.foreground(true);
  app.loaded(true);
  await app.pending;
  assert.equal(received.at(-1).enabled,false);
  assert.equal(prompt,1);
  await event('toggle');
  await event('toggle');
  assert.equal(received.at(-1).enabled,false);
  app.stop();
  assert.equal(tokenCalls,0);
  storage.clear();
  granted=true;
  app=make();
  app.loaded(true);
  app.foreground(true);
  await event('connected',{push:true});
  assert.equal(tokenCalls,1);
  await event('connected',{push:true});
  assert.equal(tokenCalls,1);
  await event('toggle');
  assert.equal(updateToken,null);
  assert.ok(received.some(x=>x.event==='register' && x.enabled===false));
  settleToken('过时');
  await new Promise(resolve=>setImmediate(resolve));
  assert.ok(!received.some(x=>x.token==='过时'));
  await event('toggle');
  assert.equal(tokenCalls,2);
  settleToken('已授权目标');
  await new Promise(resolve=>setImmediate(resolve));
  assert.ok(received.some(x=>x.token==='已授权目标' && x.enabled));
  updateToken('更新目标');
  assert.equal(received.at(-1).token,'更新目标');
  await event('connected',{push:true});
  assert.equal(tokenCalls,2);
  assert.equal(received.at(-1).token,'更新目标');
  await event('connected',{push:false});
  assert.equal(updateToken,null);
  assert.equal(app.currentToken,'');
  app.open({parameters:{paTicket:'无效内容'}});
  assert.ok(!received.some(x=>x.event==='push_open'));
  app.open({parameters:{paTicket:'7'.repeat(32)}});
  assert.deepEqual(received.at(-1),{event:'push_open',ticket:'7'.repeat(32)});
  await event('revoked');
  assert.equal(updateToken,null);
  app.stop();
  offline = true;
  storage.clear();
  granted = false;
  app = make();
  app.loaded(true);
  app.foreground(true);
  await event('connected');
  assert.equal(tokenCalls,2);
  assert.equal(prompt,1);
  console.log('PASS simulated permission, denial, restart, recovery, opt-out, per-server routing, failure and offline');
}
run().catch(error => {console.error(error);process.exitCode=1;});
