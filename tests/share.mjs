// Exercise the actual inline consent script and audio processor without
// requesting a screen, opening a socket or playing any sound.
import assert from 'node:assert/strict';
import {readFileSync} from 'node:fs';
import {runInNewContext} from 'node:vm';
import test from 'node:test';

const source = readFileSync(new URL('../src/video/share.html', import.meta.url),'utf8')
  .split('<script>')[1].split('</script>')[0];

function page() {
  const button = {}, status = {}, sound = {checked:true, parentElement:{}};
  const video = {play(){}, videoWidth:640, videoHeight:360, requestVideoFrameCallback(cb){ this.draw = cb; }};
  const screen = {stop(){ this.stopped = true; }};
  const audio = {readyState:'live', stop(){ this.stopped = true; }};
  const ws = {sent:[], send(payload){this.sent.push(payload);}, close(){this.readyState=3;}, readyState:1, bufferedAmount:0};
  const node = {port:{}, connect(){}};
  const capture = {getVideoTracks:()=>[screen],getAudioTracks:()=>[],getTracks:()=>[screen,...capture.getAudioTracks()]};
  const scope = {
    addEventListener(){}, location:{host:'127.0.0.1',pathname:'/consent'},
    WebSocket: class {constructor(){ return ws; }},
    navigator:{mediaDevices:{getDisplayMedia(opts){capture.options=opts; return capture;}}},
    document:{
      querySelector:id=>({'#action':button,'#status':status,'#sound':sound})[id],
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
      resume(){} close(){}
      createMediaStreamSource(){return {connect:()=>node};}
      audioWorklet={addModule:blob=>{capture.worklet=blob.text;}};
    },
    AudioWorkletNode:class {constructor(){ return node; }}
  };
  scope.window=scope;
  runInNewContext(source, scope);
  ws.onopen();
  return {button, status, sound, ws, node, audio, screen, capture, video};
}

test('declined sound stops capture before sharing, then allows an explicit video-only retry',async()=>{
  const {button,status,sound,ws,screen,capture}=page();
  await button.onclick();
  assert.equal(capture.options.audio,true);
  assert.ok(screen.stopped && !button.disabled && !sound.disabled);
  assert.match(status.textContent,/Falta el audio/);
  assert.deepEqual(ws.sent,[]);
  sound.checked=false;
  await button.onclick();
  assert.equal(capture.options.audio,false);
  assert.deepEqual(ws.sent,['video']);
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
