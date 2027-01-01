// Exercise the actual inline consent script and audio processor without
// requesting a screen, opening a socket or playing any sound.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('../src/video/share.html', import.meta.url),'utf8')
  .split('<script>')[1].split('</script>')[0];

function page() {
  const system={},silent={},fallback={hidden:true},button = {}, status = {}, sound = {checked:true, parentElement:{}};
  const video = {play(){}, videoWidth:640, videoHeight:360, requestVideoFrameCallback(cb){ this.draw = cb; }};
  const screen = {stop(){ this.stopped = true; }};
  const audio = {readyState:'live', getSettings:()=>({suppressLocalAudioPlayback:true}), stop(){ this.stopped = true; }};
  const ws = {sent:[], send(payload){this.sent.push(payload);}, close(){this.readyState=3;}, readyState:1, bufferedAmount:0};
  const node = {port:{}, connect(){}};
  const capture = {getVideoTracks:()=>[screen],getAudioTracks:()=>[],getTracks:()=>[screen,...capture.getAudioTracks()]};
  const scope = {
    setTimeout,clearTimeout,addEventListener(){}, location:{host:'127.0.0.1',pathname:'/consent'},
    WebSocket: class {constructor(){ return ws; }},
    navigator:{mediaDevices:{getDisplayMedia(opts){capture.calls=(capture.calls||0)+1;capture.options=opts; return capture;}}},
    document:{
      querySelector:id=>({'#system':system,'#silent':silent,'#fallback':fallback,'#action':button,'#status':status,'#sound':sound})[id],
      createElement:tag=>tag==='video'?video:{getContext:()=>({drawImage(){}})}
    },
    VideoEncoder: class {
      static isConfigSupported(){ return {supported:true}; }
      constructor({output}){ this.output=output; this.encodeQueueSize=0; }
      configure(){} close(){}
      encode(frame){ this.output({...frame,byteLength:2,copyTo:dst=>dst.set([1,2])}); }
    },
    VideoFrame: class { constructor(_,opts){ this.timestamp=opts.timestamp; } close(){} },
    URL:{createObjectURL:b=>b, revokeObjectURL(){}},
    Blob: class {constructor(parts){this.text=parts[0];}},
    AudioContext:class {
      currentTime=2.125;
      sampleRate=44100;
      resume(){} close(){}
      createMediaStreamSource(){return {connect:()=>node};}
      audioWorklet={addModule:blob=>{capture.worklet=blob.text;}};
    },
    AudioWorkletNode:class {constructor(){ return node; }}
  };
  scope.window=scope;
  runInNewContext(source, scope);
  ws.onopen();
  return {system,silent,fallback,button, status, sound, ws, node, audio, screen, capture, video};
}

test('missing audio retains the selected screen until an explicit choice',async()=>{
  const {button,fallback,system,silent,ws,screen,capture,status}=page();
  await button.onclick();
  assert.equal(capture.options.audio.suppressLocalAudioPlayback,true);
  assert.equal(capture.options.systemAudio,'exclude');
  assert.ok(!screen.stopped && !fallback.hidden && !button.disabled);
  assert.match(status.textContent,/todas las aplicaciones/);
  assert.deepEqual(ws.sent,[]);
  await system.onclick();
  await silent.onclick();
  assert.equal(capture.calls,1);
  assert.deepEqual(ws.sent,['system']);
  ws.onmessage({data:'ready'});
  assert.match(status.textContent,/audio del equipo/);
  screen.onended();
  assert.ok(screen.stopped && button.hidden && fallback.hidden && ws.readyState===3);
});

test('a missing browser track also allows video only without opening a second picker',async()=>{
  const {button,silent,capture,ws}=page();
  await button.onclick();
  await silent.onclick();
  assert.equal(capture.calls,1);
  assert.deepEqual(ws.sent,['video']);
});

test('cancelling the prompt cannot start system capture even after an obsolete click',async()=>{
  const {button,system,screen,ws}=page();
  await button.onclick();
  await button.onclick();
  await system.onclick();
  assert.ok(screen.stopped);
  assert.deepEqual(ws.sent,[]);
});

test('explicit video-only sharing skips the audio prompt',async()=>{
  const {button,sound,ws,capture,fallback}=page();
  sound.checked=false;
  await button.onclick();
  assert.equal(capture.options.audio,false);
  assert.ok(fallback.hidden);
  assert.deepEqual(ws.sent,['video']);
});

test('monitor errors remain visible after connection close',async()=>{
  const {button,system,ws,status,screen}=page();
  await button.onclick();
  await system.onclick();
  ws.onmessage({data:'audio-failed'});
  ws.onclose({wasClean:true});
  assert.match(status.textContent,/salida predeterminada/);
  assert.ok(screen.stopped);
});

test('no confirmed local suppression asks before sharing any other audio',async()=>{
  for (const flag of [false,undefined]) {
    const {button,ws,audio,screen,capture,fallback,status,silent}=page();
    capture.getAudioTracks=()=>[audio];
    audio.getSettings=()=>({suppressLocalAudioPlayback:flag});
    await button.onclick();
    assert.ok(audio.stopped && !screen.stopped && !fallback.hidden);
    assert.match(status.textContent,/silenciar/);
    assert.deepEqual(ws.sent,[]);
    await silent.onclick();
    assert.deepEqual(ws.sent,['video']);
  }
});

test('media tracks carry the same capture timestamp and notify on audio loss',async()=>{
  const {button,status,ws,node,audio,screen,capture,video}=page();
  capture.getAudioTracks=()=>[audio];
  await button.onclick();
  assert.deepEqual(ws.sent,['stereo']);
  ws.onmessage({data:'ready'});
  await new Promise(resolve=>setImmediate(resolve));
  let processor;
  runInNewContext(capture.worklet,{
    currentTime:2.125,
    AudioWorkletProcessor:class {port={postMessage:data=>node.port.onmessage({data})};},
    registerProcessor:(_,Processor)=>{processor=new Processor();}
  });
  processor.process([[[1,-1]]]);
  video.draw(5000);
  assert.equal(ws.sent.length,3);
  for (const [index,kind] of [[1,2],[2,1]]) {
    const data=Buffer.from(ws.sent[index]);
    assert.equal(data[0],kind);
    assert.equal(data.readBigUInt64LE(1),2125000n);
    assert.deepEqual([...data.subarray(9)],kind===2?[255,127,255,127,1,128,1,128]:[1,2]);
  }
  audio.muted=true;
  audio.onmute();
  assert.match(status.textContent,/pausado/);
  audio.onended();
  assert.match(status.textContent,/interrumpió/);
  assert.ok(screen.stopped && audio.stopped && button.hidden);
});
