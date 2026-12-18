// Offline geometry inspection, only for the synthetic surface-lab build.
// node geometry-report.mjs output.html captured.json [captured.json ...]
// Each JSON must have a corresponding raw RGBA file from the same settled frame.
import {readFileSync, writeFileSync} from 'node:fs'
import {deflateSync, crc32} from 'node:zlib'
import {basename} from 'node:path'
import {strict as assert} from 'node:assert'

function u32(n) { const b=Buffer.alloc(4); b.writeUInt32BE(n); return b }
function chunk(type,bytes) {
  const pair=Buffer.concat([Buffer.from(type),bytes])
  return Buffer.concat([u32(bytes.length),pair,u32(crc32(pair))])
}
function encode(w,h,pixels) {
  // Lossless serialization of the unmodified renderer buffer for browsers.
  const ihdr=Buffer.concat([u32(w),u32(h),Buffer.from([8,6,0,0,0])])
  const stride=w*4
  const rows=Buffer.alloc((stride+1)*h)
  for(let i=0;i<h;i++) pixels.copy(rows,i*(stride+1)+1,i*stride,(i+1)*stride)
  return Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'),chunk('IHDR',ihdr),
    chunk('IDAT',deflateSync(rows)),chunk('IEND',Buffer.alloc(0))]).toString('base64')
}
function frame(file) {
  assert.match(file,/\.json$/)
  const {width:w,height:h,shape}=JSON.parse(readFileSync(file,'utf8'))
  const {display:[W,H],root:[rx,ry,rw,rh],rect:[ox,oy],scale,holes,corners,waterfall,pad,keyboard}=JSON.parse(shape)
  const [l,t,r,b,sl,sr]=pad
  const x=ox+rx+l, y=oy+ry+t
  assert.ok([x,y,w,h,W,H,rx,ry,rw,rh,ox,oy,keyboard,...holes.flat(),...corners.flat(),...waterfall,...pad]
    .every(n=>Number.isInteger(n)&&n>=0),'Invalid geometry')
  assert.ok(Math.abs(w-rw+l+r)<=1&&Math.abs(h-rh+t+b)<=1&&x+w<=W+1&&y+h<=H+1,
    'Frame and metrics disagree, wait until rotation settles and recapture')
  const pixels=readFileSync(file.replace(/\.json$/,'.rgba'))
  assert.equal(pixels.length,4*w*h)
  const ink=(px,py)=>{
    const index=((py-y)*w+px-x)*4
    if(px<x || py<y || px>=x+w || py>=y+h) return false
    const red=pixels[index],green=pixels[index+1],blue=pixels[index+2]
    const light=pixels[0]+pixels[1]+pixels[2]>3*128
    return light ? (red+green+blue)<3*160 : (red+green+blue)>3*160
  }
  const radii=[0,0,0,0]
  // For non-standard corner centers use the reported center, not the radius as a center.
  const ends=[[0,0],[W,0],[W,H],[0,H]]
  for(const [pos,cx,cy,radius] of corners) {
    assert.ok(pos>=0&&pos<4)
    radii[pos]=radius; ends[pos]=[cx,cy]
  }
  const [[ax,ay],[bx,by],[cx,cy],[dx,dy]]=ends
  const [a,j,c,d]=radii
  const arc=(r,x,y)=>r?' A '+r+' '+r+' 0 0 1 '+x+' '+y:' L '+x+' '+y
  const path='M '+ax+' '+(ay-a)+' L '+bx+' '+(by-j)+arc(j,bx+j,by)+' L '+(cx+c)+' '+cy+arc(c,cx,cy+c)
    +' L '+dx+' '+(dy+d)+arc(d,dx-d,dy)+' L '+(ax-a)+' '+ay+arc(a,ax,ay-a)+' Z'
  let overlap=0,nearby=null
  for(const [hx,hy,hw,hh] of holes){
    for(let py=Math.max(hy,y);py<Math.min(hy+hh,y+h);py++) {
      for(let px=Math.max(hx,x);px<Math.min(hx+hw,x+w);px++) if(ink(px,py))overlap++
      if(hy>hx && hx+hw<W/2 || hx>W/2 && W-hx-hw<hy) {
        const left=hx<W/2
        for(let i=0;i<w;i++){
          const px=left?x+i:x+w-1-i
          if(ink(px,py)) {nearby=Math.min(nearby??Infinity,left?px-hx-hw:hx-px-1); break}
        }
      }
    }
  }
  console.log(basename(file),W+'×'+H,'area',w+'×'+h,'position',x,y,'holes',holes,'extra',sl,sr,'ink overlap',overlap,'adjacent ink',nearby)
  return {W,H,w,h,x,y,scale,holes,waterfall,radii,nearby,overlap,keyboard,sl,sr,
    root:[ox+rx,oy+ry,rw,rh],path,image:encode(w,h,pixels)}
}
const [out,...inputs]=process.argv.slice(2)
assert.ok(out?.endsWith('.html') && inputs.length, 'Expected output.html and one or more JSON files')
const frames=inputs.map(frame)
const template=String.raw`<!doctype html>
<html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>屏幕边界实测 · Personal Agent</title>
<style>
*{box-sizing:border-box}body{margin:0;background:#f4f5f4;color:#162e31;font:15px/1.6 "Microsoft YaHei UI",sans-serif}
main{max-width:1270px;margin:auto;padding:28px 36px}header,nav,footer,.data,.bar{display:flex;align-items:center;gap:14px;flex-wrap:wrap}header{justify-content:space-between;margin-bottom:14px}
h1{font-size:25px;letter-spacing:.02em;margin:0}p{margin:.4em 0}.sub,footer,.caption{color:#516160;font-size:14px}
nav{gap:2px;background:#e1e6e4;border-radius:12px;padding:4px}button{font:inherit;border:0;padding:6px 14px;background:transparent;border-radius:9px;color:#344949;cursor:pointer}
[aria-pressed=true]{background:white;color:#0a594d;font-weight:bold;box-shadow:0 1px 3px #00251f1f}
.stage{background:#202d32;display:grid;place-items:center;border-radius:15px;overflow:auto;padding:18px 20px}
svg{display:block;max-height:min(64vh,760px);width:100%;height:auto}
.bar{justify-content:space-between;margin:16px 0 10px;gap:8px}label{cursor:pointer;margin-right:15px;white-space:nowrap;font-size:14px}input{vertical-align:middle;accent-color:#146954}
.data{align-items:start;margin-top:16px;gap:0}.data section{flex:1;border-left:1px solid #cdd5d3;padding-left:20px}.data section:first-child{border:none;padding-left:0}.data strong{display:block;font:600 22px/1.4 Segoe UI,sans-serif}
.data span{color:#475957;font-size:14px}footer{border-top:1px solid #ced8d7;margin-top:18px;padding-top:10px;gap:8px}footer b{color:#2b4041}#info{font-variant-numeric:tabular-nums;font-size:14px}
@media(max-width:840px){main{padding:12px}.data{display:grid;grid-template-columns:1fr 1fr;row-gap:14px}.data section:nth-child(odd){border:0;padding-left:0}.stage{padding:10px}.data strong{font-size:18px}button{font-size:13px;padding:7px}.bar label{margin-right:6px}}
</style>
<main>
<header><div><h1>屏幕边界实测</h1><div class="sub">Personal Agent　/　鸿蒙原生实验 · 单位为物理像素</div></div><nav></nav></header>
<div class="bar"><div><label><input id="mask" type="checkbox" checked> 屏幕圆角</label><label><input id="hole" type="checkbox" checked> 前摄外接框</label><label><input id="view" type="checkbox" checked> 绘制边界</label></div><div id="info"></div></div>
<div class="stage"></div><div class="data"></div>
<footer><div id="desc"></div><div>圆角按系统圆心和半径重建。红色斜纹是系统报告的遮挡外接框，实际开孔轮廓可能更小。青线标出 Slint 画面，灰色代表应用外的区域。键盘只画占位，未采集键盘或桌面。</div></footer>
</main>
<script>
const frames=__FRAMES__
const $=s=>document.querySelector(s)
let index=Math.max(0,Math.min(frames.length-1,Number(location.hash.slice(1))||0))
function show(){
 const f=frames[index]
 const {W,H,w,h,x,y,root:[rx,ry,rw,rh],waterfall:[wl,wt,wr,wb],radii,keyboard,holes,sl,sr}=f
 const parts=[]
 const rect=(x,y,w,h,fill,extra='')=>'<rect x="'+x+'" y="'+y+'" width="'+w+'" height="'+h+'" fill="'+fill+'" '+extra+'/>'
 parts.push('<svg role="img" aria-label="鸿蒙应用像素与遮挡区域对照" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 '+W+' '+H+'">',
 '<defs><clipPath id="shape"><path d="'+f.path+'"/></clipPath><pattern id="hatch" width="16" height="16" patternUnits="userSpaceOnUse"><rect width="16" height="16" fill="#6a272c"/><path d="M-2 2 2 -2 M0 16 16 0 M14 18 18 14" stroke="#ff9b89" stroke-width="5"/></pattern></defs>',
 $('#mask').checked?'<g clip-path="url(#shape)">':'<g>',rect(0,0,W,H,'#c5cfd0'),rect(rx,ry,rw,rh,'#fcfcfa'),
 '<image x="'+x+'" y="'+y+'" width="'+w+'" height="'+h+'" href="data:image/png;base64,'+f.image+'"/>')
 if(keyboard){
   parts.push(rect(0,H-keyboard,W,keyboard,'#dbe2e3'),
   '<text text-anchor="middle" x="'+W/2+'" y="'+(H-keyboard/2)+'" font-size="44" fill="#3b555e">系统键盘占位　'+keyboard+' px</text>')
 }
 if($('#view').checked){
   parts.push(rect(x+2,y+2,w-4,h-4,'none','stroke="#038574" stroke-width="4"'))
   if(sl||sr) parts.push(rect(x+sl,y,w-sl-sr,h,'none','stroke="#007362" stroke-width="3" stroke-dasharray="12 12"'))
 }
 if($('#hole').checked){
   for(const box of [[0,0,wl,H],[0,0,W,wt],[W-wr,0,wr,H],[0,H-wb,W,wb]]) parts.push(rect(...box,'#ec9e3460'))
   for(const box of holes) parts.push(rect(...box,'url(#hatch)'))
 }
 parts.push('</g></svg>'); $('.stage').innerHTML=parts.join('')
 $('#info').textContent='屏幕 '+W+' × '+H+'　·　'+f.scale+' px / vp'
 const stat=(label,val)=>'<section><span>'+label+'</span><strong>'+val+'</strong></section>'
 $('.data').innerHTML=stat('系统留给应用的区域',rw+' × '+rh)+stat('实际绘制区域',w+' × '+h)+stat('应用内左 / 右留边',(x-rx)+' / '+(rx+rw-x-w))+stat('应用内上 / 下留边',(y-ry)+' / '+(ry+rh-y-h))
 const details=[...new Set(radii)].join(' / ')
 const box=holes.map(([l,t,w,h])=>'横向 '+l+'–'+(l+w)+'，纵向 '+t+'–'+(t+h)).join('。')
 $('#desc').innerHTML='<b>圆角半径 '+details+' px</b>　'+(box?'前摄外接框'+box+'。':'未报告挖孔。')+(f.nearby!==null?'同一高度的高对比内容离外接框最近 '+f.nearby+' px。':'')+(keyboard?'键盘占全屏高度的 '+(keyboard/H*100).toFixed(1)+'%。':'')
 ;[...document.querySelectorAll('button')].forEach((b,i)=>b.setAttribute('aria-pressed',i===index))
}
frames.forEach((f,i)=>{
 const b=document.createElement('button')
 b.textContent=(f.W>f.H?'横屏':'竖屏')+(f.keyboard?' · 打字':' · 阅读')
 b.onclick=()=>{index=i;location.hash=i;show()}
 $('nav').append(b)
})
window.onhashchange=()=>{if(frames[Number(location.hash.slice(1))]){index=Number(location.hash.slice(1));show()}}
document.querySelectorAll('input').forEach(el=>el.onchange=show);show()
</script></html>`
writeFileSync(out,template.replace("__FRAMES__",()=>JSON.stringify(frames)))
