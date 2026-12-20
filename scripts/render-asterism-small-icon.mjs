import fs from 'node:fs';
import { deflateSync } from 'node:zlib';

// Optical-size variant for Windows: join the yellow silhouette, keep one
// violet headstock and let the slightly brighter strap read at 16 pixels.
// The large icon frames and the main navigation artwork are not redrawn.
const art = [
  ['#FFCC00', [
    ['M', 11.2, 2.15], ['C', 11.6, 1.25, 12.6, 1.25, 13.0, 2.15],
    ['L', 14.9, 6.45], ['C', 15.1, 6.9, 14.5, 7.45, 13.9, 7.37],
    ['C', 13.6, 7.29, 13.3, 7.05, 13.18, 6.75],
    ['C', 13.0, 7.95, 14.65, 9.53, 15.6, 9.07],
    ['C', 16.05, 8.86, 16.25, 8.05, 16.85, 8.14],
    ['L', 22.0, 8.86], ['C', 22.9, 9.0, 23.05, 10.0, 22.4, 10.6],
    ['L', 17.8, 14.7], ['L', 18.9, 21.2], ['C', 19.05, 22.1, 18.3, 22.55, 17.55, 22.15],
    ['L', 12.0, 19.13], ['L', 6.15, 22.22], ['C', 5.45, 22.6, 4.74, 22.08, 4.9, 21.22],
    ['L', 6.16, 14.7], ['L', 1.05, 10.15], ['C', 0.5, 9.65, 0.82, 8.75, 1.56, 8.66],
    ['L', 8.31, 7.91], ['L', 11.2, 2.15]
  ]],
  ['#7844EB', [
    ['M', 2.1, 4.06], ['L', 4.34, 3.58], ['L', 5.19, 1.02],
    ['Q', 5.38, 0.46, 5.86, 0.84], ['L', 8.02, 3.50],
    ['Q', 8.22, 3.74, 8.1, 4.05], ['L', 7.35, 5.80],
    ['Q', 7.22, 6.13, 6.80, 6.04], ['Q', 4.92, 5.55, 3.7, 6.6],
    ['Q', 3.43, 6.83, 3.19, 6.57], ['L', 1.84, 4.79],
    ['Q', 1.46, 4.24, 2.1, 4.06]
  ]],
  ['#46A982', [
    ['M', 6.58, 7.32], ['C', 4.94, 7.02, 4.1, 8.55, 4.53, 10.67],
    ['C', 5.19, 13.97, 11.94, 18.44, 16.85, 19.42],
    ['C', 19.69, 19.98, 21.62, 18.9, 21.22, 16.52],
    ['C', 21.01, 15.33, 20.4, 14.86, 20.22, 15.95],
    ['C', 20.06, 16.79, 19.48, 17.07, 17.7, 16.72],
    ['C', 13.14, 15.78, 7.52, 11.84, 6.26, 9.36],
    ['C', 5.78, 8.4, 6.29, 8.13, 6.9, 8.0],
    ['C', 7.31, 7.9, 7.17, 7.43, 6.58, 7.32]
  ]],
];
const flatten = (commands) => {
  const polygon = [];
  for (const [op, ...v] of commands) {
    if (op === 'M' || op === 'L') { polygon.push(v); continue; }
    const [x0, y0] = polygon.at(-1);
    for (let i = 1; i <= 12; i++) {
      const t = i / 12, u = 1 - t;
      polygon.push(op === 'Q'
        ? [u*u*x0+2*u*t*v[0]+t*t*v[2], u*u*y0+2*u*t*v[1]+t*t*v[3]]
        : [u*u*u*x0+3*u*u*t*v[0]+3*u*t*t*v[2]+t*t*t*v[4],
           u*u*u*y0+3*u*u*t*v[1]+3*u*t*t*v[3]+t*t*t*v[5]]);
    }
  }
  return polygon;
};
const shapes = art.map(([fill, commands]) => [
  Buffer.from(fill.slice(1), 'hex'), flatten(commands)
]).reverse();
function contains(path, x, y) {
  let inside = false;
  for (let i=0, j=path.length-1; i<path.length; j=i++) {
    const [ax,ay]=path[i], [bx,by]=path[j];
    if ((ay>y)!==(by>y) && x<(bx-ax)*(y-ay)/(by-ay)+ax) inside=!inside;
  }
  return inside;
}
const crcTable = Array.from({length: 256}, (_, v) => {
  for (let i=0;i<8;i++) v=(v&1?0xedb88320:0)^(v>>>1);
  return v>>>0;
});
function chunk(type, body) {
  const b=Buffer.alloc(body.length+12); b.writeUInt32BE(body.length,0);
  b.write(type,4,'ascii'); body.copy(b,8);
  let c=0xffffffff;
  for(const v of b.subarray(4,-4)) c=crcTable[(c^v)&255]^(c>>>8);
  b.writeUInt32BE((c^0xffffffff)>>>0,b.length-4);
  return b;
}
function png(size) {
  const header=Buffer.alloc(13), rows=Buffer.alloc(size*(4*size+1)), shift=24/size;
  header.writeUInt32BE(size,0); header.writeUInt32BE(size,4); header[8]=8; header[9]=6;
  const samples=10;
  for(let y=0;y<size;y++) for(let x=0;x<size;x++) {
    const sums=[0,0,0]; let solid=0;
    for(let sy=0;sy<samples;sy++) for(let sx=0;sx<samples;sx++) {
      const px=(x+(sx+.5)/samples)*shift, py=(y+(sy+.5)/samples)*shift;
      const layer=shapes.find(([,path])=>contains(path,px,py));
      if(layer){ solid++; for(let k=0;k<3;k++) sums[k]+=layer[0][k]; }
    }
    const at=y*(size*4+1)+1+x*4;
    if(solid) for(let k=0;k<3;k++) rows[at+k]=Math.round(sums[k]/solid);
    rows[at+3]=Math.round(255*solid/samples**2);
  }
  return Buffer.concat([Buffer.from('89504e470d0a1a0a','hex'), chunk('IHDR',header),
    chunk('IDAT',deflateSync(rows,{level:9})), chunk('IEND',Buffer.alloc(0))]);
}
const target=new URL('../egui-app/assets/branding/', import.meta.url);
const icoUrl=new URL('Asterism.ico',target), windowUrl=new URL('Asterism-Window-Icon.png',target);
const input=fs.readFileSync(icoUrl), small=new Set([16,20,24,32,40,48]);
const n=input.readUInt16LE(4), index=Buffer.from(input.subarray(0,6+n*16)), frames=[];
const seen=new Set();
let offset=index.length, windowImage;
for(let i=0;i<n;i++){
  const j=6+i*16, size=input[j]||256, height=input[j+1]||256;
  const originalOffset=input.readUInt32LE(j+12);
  const end=originalOffset+input.readUInt32LE(j+8);
  if(end>input.length || size!==height) throw Error('Unexpected Asterism.ico frame');
  const frame=small.has(size)?png(size):input.subarray(originalOffset,end);
  if(small.has(size)) seen.add(size);
  if(size===48) windowImage=frame;
  index.writeUInt32LE(frame.length,j+8);index.writeUInt32LE(offset,j+12);
  frames.push(frame);offset+=frame.length;
}
if(seen.size!==small.size || !windowImage) throw Error('Missing small Windows icon frames');
const output=Buffer.concat([index,...frames]);
if(process.argv.includes('--check')){
  if(!input.equals(output)||!fs.readFileSync(windowUrl).equals(windowImage))
    throw Error('Small Asterism icon assets are not current');
}else{
  fs.writeFileSync(icoUrl,output);fs.writeFileSync(windowUrl,windowImage);
}
console.log('Asterism Windows icons: 16, 20, 24, 32, 40, 48px ready');

