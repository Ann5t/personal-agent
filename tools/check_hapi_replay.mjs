import assert from "node:assert/strict"
import {resolve} from "node:path"
import {pathToFileURL} from "node:url"
if(!process.argv[2]) throw Error("Expected upstream checkout path")
const source = path => pathToFileURL(resolve(process.argv[2], "hub/src", path)).href
const {SSEManager} = await import(source("sse/sseManager.ts"))
const {VisibilityTracker} = await import(source("visibility/visibilityTracker.ts"))
const server=()=>new SSEManager(0,new VisibilityTracker())
const s=server(), events=[]
const opts={id:"client",namespace:"a",all:true,send:(e,id)=>{events.push([e.sessionId,id])},sendHeartbeat:()=>{}}
const emit=(sessionId,namespace="a")=>s.broadcast({type:"session-updated",namespace,sessionId})
assert.equal(s.subscribe(opts).resume,"gap")
emit("first")
await Promise.resolve()
const resumeFrom=events[0][1]
s.unsubscribe("client")
emit("other","b");emit("missed")
const restored=s.subscribe({...opts,resumeFrom})
assert.equal(restored.resume,"ok")
assert.deepEqual(restored.replay.map(x=>x.event.sessionId),["missed"])
emit("live")
assert.equal(events.length,1)
await s.drainPending("client")
assert.equal(events[1][0],"live")
assert.equal(s.subscribe({...opts,id:"b",namespace:"b",resumeFrom}).resume,"gap")
assert.equal(server().subscribe({...opts,resumeFrom}).resume,"gap")
console.log("initial gap, scoped replay, ordered drain, namespace change, restart OK")
