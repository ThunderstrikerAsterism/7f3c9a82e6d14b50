import fs from 'node:fs';
import { deflateSync, inflateSync } from 'node:zlib';

const target = new URL('../egui-app/assets/branding/', import.meta.url);
const signature = Buffer.from('89504e470d0a1a0a','hex');

// Use the approved drawing rather than redrawing the silhouette at small sizes.
function decodeRgba(png) {
  if (!png.subarray(0, 8).equals(signature)) throw Error('Expected PNG');
  const width = png.readUInt32BE(16), height = png.readUInt32BE(20);
  if (!png.subarray(24, 29).equals(Buffer.from([8, 6, 0, 0, 0])) ||
      !width || width !== height) throw Error('Expected square 8-bit RGBA');
  const chunks = [];
  for (let i=8; i+12<=png.length;) {
    const length=png.readUInt32BE(i);
    if (i+12+length>png.length) throw Error('Truncated PNG chunk');
    if (png.toString('ascii',i+4,i+8)==='IDAT') chunks.push(png.subarray(i+8,i+8+length));
    i+=12+length;
  }
  const raw=inflateSync(Buffer.concat(chunks)), stride=width*4;
  if (raw.length!==height*(stride+1)) throw Error('Unexpected PNG row size');
  const pixels=Buffer.alloc(width*height*4);
  const paeth=(a,b,c)=>{
    const p=a+b-c, da=Math.abs(p-a), db=Math.abs(p-b), dc=Math.abs(p-c);
    return da<=db&&da<=dc?a:db<=dc?b:c;
  };
  for (let y=0; y<height; y++) {
    const filter=raw[y*(stride+1)];
    if (filter>4) throw Error('Unexpected PNG filter');
    for (let x=0; x<stride; x++) {
      const i=y*stride+x, a=x>=4?pixels[i-4]:0,
        b=y?pixels[i-stride]:0, c=y&&x>=4?pixels[i-stride-4]:0;
      const predictor=[0,a,b,(a+b)>>1,paeth(a,b,c)][filter];
      pixels[i]=(raw[y*(stride+1)+1+x]+predictor)&255;
    }
  }
  return { width, pixels };
}
const master = decodeRgba(fs.readFileSync(new URL('Asterism-Icon.png', target)));
const masterHasBackground = master.pixels.every((value, i) => i % 4 !== 3 || value === 255);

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
function png(size, frame={ width:size, height:size, left:0, top:0 }) {
  const { width, pixels } = master;
  const header=Buffer.alloc(13), rows=Buffer.alloc(frame.height*(4*frame.width+1));
  header.writeUInt32BE(frame.width,0); header.writeUInt32BE(frame.height,4); header[8]=8; header[9]=6;
  const scale=width/size;
  let transparent=0, opaque=0, artwork=0;
  for (let y=0; y<size; y++) for (let x=0; x<size; x++) {
    const x0=x*scale, y0=y*scale, x1=(x+1)*scale, y1=(y+1)*scale;
    const sums=[0,0,0]; let alpha=0;
    for (let py=Math.floor(y0); py<Math.min(width,Math.ceil(y1)); py++) {
      const h=Math.min(py+1,y1)-Math.max(py,y0);
      for (let px=Math.floor(x0); px<Math.min(width,Math.ceil(x1)); px++) {
        const i=(py*width+px)*4;
        const w=h*(Math.min(px+1,x1)-Math.max(px,x0))*pixels[i+3];
        alpha+=w;
        for (let c=0; c<3; c++) sums[c]+=w*pixels[i+c];
      }
    }
    const at=(y+frame.top)*(frame.width*4+1)+1+(x+frame.left)*4, coverage=alpha/(255*scale*scale);
    // Suppress fringe pixels, but never paint any pixel outside the source art.
    const a=Math.round(255*Math.max(0,Math.min(1,(coverage-.19)/.70)));
    if (a) for (let c=0; c<3; c++) rows[at+c]=Math.round(sums[c]/alpha);
    rows[at+3]=a;
    if (a && Math.max(...rows.subarray(at,at+3)) - Math.min(...rows.subarray(at,at+3)) >= 35) artwork++;
    if (!a) transparent++;
    if (a===255) opaque++;
  }
  // Both the original clear-backed artwork and the newly approved dark-backed
  // square must contain conspicuous artwork at every generated size.
  if (artwork<size*size*.14 || (masterHasBackground ? opaque!==size*size :
      transparent<size*size*.30 || opaque<size*size*.14)) throw Error('Unexpected icon coverage');
  return Buffer.concat([signature, chunk('IHDR',header),
    chunk('IDAT',deflateSync(rows,{level:9})), chunk('IEND',Buffer.alloc(0))]);
}
const icoUrl=new URL('Asterism.ico',target), windowUrl=new URL('Asterism-Window-Icon.png',target);
const navUrl=new URL('Asterism-Nav-Mark-2x.png',target);
const navImage=png(90,{width:140,height:96,left:25,top:2});
const input=fs.readFileSync(icoUrl), sizes=new Set([16,20,24,32,40,48,64,96,128,256]);
const n=input.readUInt16LE(4), index=Buffer.from(input.subarray(0,6+n*16)), frames=[];
const seen=new Set();
let offset=index.length, windowImage;
for(let i=0;i<n;i++){
  const j=6+i*16, size=input[j]||256, height=input[j+1]||256;
  const originalOffset=input.readUInt32LE(j+12);
  const end=originalOffset+input.readUInt32LE(j+8);
  if(end>input.length || size!==height) throw Error('Unexpected Asterism.ico frame');
  if(!sizes.has(size)||seen.has(size)) throw Error('Unexpected Windows icon size');
  const frame=png(size);
  seen.add(size);
  if(size===48) windowImage=frame;
  index.writeUInt32LE(frame.length,j+8);index.writeUInt32LE(offset,j+12);
  frames.push(frame);offset+=frame.length;
}
if(seen.size!==sizes.size || !windowImage) throw Error('Missing Windows icon frames');
const output=Buffer.concat([index,...frames]);
if(process.argv.includes('--check')){
  if(!input.equals(output)||!fs.readFileSync(windowUrl).equals(windowImage)||!fs.readFileSync(navUrl).equals(navImage))
    throw Error('Asterism icon or navigation assets are not current');
}else{
  fs.writeFileSync(icoUrl,output);fs.writeFileSync(windowUrl,windowImage);fs.writeFileSync(navUrl,navImage);
}
console.log('Asterism navigation mark and Windows icon frames (16–256px) are current');

