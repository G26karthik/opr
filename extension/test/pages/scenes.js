// Deterministic synthetic scenes. draw(ctx,i) paints frame i; key(i) says whether anything changed since i-1.
export const W=1920,H=1080,FPS=30;
const rnd=s=>{let x=Math.imul(s^0x9e3779b9,0x85ebca6b);x^=x>>>13;x=Math.imul(x,0xc2b2ae35);x^=x>>>16;return (x>>>0)/4294967296;};
const words='const let await function return stream frame encoder packet timeline buffer writer track sample index offset duration for of if else null true false import from export class new this private static async'.split(' ');
const line=(n)=>{let s=' '.repeat(2*(Math.floor(rnd(n)*4)));const k=3+Math.floor(rnd(n+7e3)*9);for(let j=0;j<k;j++)s+=words[Math.floor(rnd(n*31+j)*words.length)]+(rnd(n*17+j)>.7?'(':' ');return s;};
const cols=['#c678dd','#e5c07b','#98c379','#61afef','#abb2bf','#e06c75'];
function code(c,i){ c.fillStyle='#1e2127';c.fillRect(0,0,W,H);c.fillStyle='#16181d';c.fillRect(0,0,300,H);c.font='15px sans-serif';c.fillStyle='#9aa0aa';for(let k=0;k<34;k++)c.fillText('src/'+words[k%words.length]+'_'+k+'.ts',24,40+k*30);
 c.font='17px Consolas,monospace';const typed=Math.floor(i/3);for(let r=0;r<44;r++){const s=line(r+100);let x=360;c.fillStyle='#565c66';c.fillText(String(r+1),316,30+r*24);const cut=r===22?typed%60:1e9;let used=0;for(const w of s.split(/(?<= )/)){if(used>=cut)break;const t=w.slice(0,cut-used);used+=w.length;c.fillStyle=cols[(w.length+r)%6];c.fillText(t,x,30+r*24);x+=c.measureText(t).width;}
  if(r===22&&Math.floor(i/15)%2===0){c.fillStyle='#fff';c.fillRect(x+1,14+r*24,2,20);}}}
const para=(c,n,x,y,w)=>{let cx=x;for(let j=0;j<90;j++){const t=words[Math.floor(rnd(n*97+j)*words.length)]+' ';const m=c.measureText(t).width;if(cx+m>x+w){cx=x;y+=27;}c.fillText(t,cx,y);cx+=m;}return y;};
function scrollY(i){const p=i%150;return Math.floor(i/150)*900+(p<45?900*(0.5-0.5*Math.cos(Math.PI*p/45)):900);}
function scroll(c,i){const y0=Math.round(scrollY(i));c.fillStyle='#fff';c.fillRect(0,0,W,H);for(let n=Math.floor(y0/330);n<(y0+H)/330+1;n++){const y=n*330-y0+40;c.fillStyle='#111';c.font='600 26px sans-serif';c.fillText('Section '+n+' '+words[n%30],420,y);c.font='18px Georgia,serif';c.fillStyle='#222';para(c,n,420,y+38,1080);if(n%3===1){for(let b=0;b<12;b++){c.fillStyle=cols[b%6];c.fillRect(1560+b*22,y+200-rnd(n*9+b)*160,16,rnd(n*9+b)*160);}}}
 c.fillStyle='#f3f4f6';c.fillRect(0,0,W,0);}
function cursor(i){const s=Math.floor(i/60),f=Math.min(1,(i%60)/22),e=0.5-0.5*Math.cos(Math.PI*f);const p=k=>[200+rnd(k*3+1)*1500,120+rnd(k*3+2)*840];const a=p(s),b=p(s+1);return [Math.round(a[0]+(b[0]-a[0])*e),Math.round(a[1]+(b[1]-a[1])*e)];}
function app(c,i){const pg=Math.floor(i/150);c.fillStyle='#f6f7f9';c.fillRect(0,0,W,H);c.fillStyle='#fff';c.fillRect(0,0,W,64);c.fillStyle='#1f2937';c.fillRect(0,64,240,H);c.font='600 20px sans-serif';c.fillStyle='#111';c.fillText('Workspace / '+words[pg+3],32,40);c.font='16px sans-serif';for(let k=0;k<14;k++){c.fillStyle=k===pg%14?'#374151':'#1f2937';c.fillRect(12,84+k*46,216,38);c.fillStyle='#e5e7eb';c.fillText(words[k+5]+' '+k,34,109+k*46);}
 for(let r=0;r<18;r++)for(let q=0;q<6;q++){c.fillStyle=r%2?'#fff':'#f9fafb';c.fillRect(272+q*268,150+r*48,268,48);c.fillStyle=q===5?cols[Math.floor(rnd(pg*999+r)*6)]:'#374151';c.fillText(words[Math.floor(rnd(pg*777+r*13+q)*30)]+' '+Math.floor(rnd(pg*7+r*q)*9999),290+q*268,180+r*48);}
 const [x,y]=cursor(i);c.fillStyle='#000';c.strokeStyle='#fff';c.lineWidth=1.5;c.beginPath();c.moveTo(x,y);c.lineTo(x,y+19);c.lineTo(x+5,y+15);c.lineTo(x+8,y+22);c.lineTo(x+11,y+21);c.lineTo(x+8,y+14);c.lineTo(x+14,y+14);c.closePath();c.fill();c.stroke();}
export function camera(c,i,cx=1760,cy=920,R=120){c.save();c.beginPath();c.arc(cx,cy,R,0,7);c.clip();const dx=8*Math.sin(i/19)+3*Math.sin(i/7),dy=5*Math.sin(i/23);const g=c.createLinearGradient(cx-R,cy-R,cx+R,cy+R);g.addColorStop(0,'#7a8894');g.addColorStop(1,'#46505a');c.fillStyle=g;c.fillRect(cx-R,cy-R,2*R,2*R);
 c.fillStyle='#2d3f63';c.beginPath();c.ellipse(cx+dx*.5,cy+R*.95,R*.8,R*.5,0,0,7);c.fill();const f=c.createRadialGradient(cx+dx-14,cy+dy-24,8,cx+dx,cy+dy-8,R*.55);f.addColorStop(0,'#e8bd9c');f.addColorStop(1,'#a87455');c.fillStyle=f;c.beginPath();c.ellipse(cx+dx,cy+dy-8,R*.38,R*.5,0,0,7);c.fill();c.fillStyle='#35241b';c.beginPath();c.ellipse(cx+dx,cy+dy-46,R*.4,R*.27,0,Math.PI,0);c.fill();c.fillRect(cx+dx-22,cy+dy-14,10,4);c.fillRect(cx+dx+12,cy+dy-14,10,4);c.fillStyle='#8c3b3b';c.fillRect(cx+dx-13,cy+dy+22,26,3+4*Math.abs(Math.sin(i/4)));
 // sensor noise, new in every picture
 const im=c.getImageData(cx-R,cy-R,2*R,2*R),d=im.data;let s=(i*7919+13)|0;for(let k=0;k<d.length;k+=4){s=Math.imul(s,1664525)+1013904223|0;const n=((s>>>24)-128)/26;d[k]+=n;d[k+1]+=n;d[k+2]+=n;}
 noise.width=noise.height=2*R;nctx.putImageData(im,0,0);c.drawImage(noise,cx-R,cy-R);c.restore();}
const noise=new OffscreenCanvas(240,240),nctx=noise.getContext('2d');
function motion(c,i){const g=c.createLinearGradient(0,0,W,H);g.addColorStop(0,'hsl('+(i*2%360)+',60%,35%)');g.addColorStop(1,'hsl('+((i*2+120)%360)+',60%,55%)');c.fillStyle=g;c.fillRect(0,0,W,H);for(let k=0;k<80;k++){c.fillStyle='hsl('+(k*37%360)+',70%,60%)';const a=i/20+k;c.beginPath();c.arc(W/2+Math.cos(a*(0.5+rnd(k)))*900*rnd(k+50),H/2+Math.sin(a*(0.4+rnd(k+9)))*500*rnd(k+70),12+30*rnd(k+5),0,7);c.fill();}}
// A film: leaves of every size that drift, a slow zoom, and grain. Harder than smooth shapes, as real video is.
const leaves=(()=>{const c=new OffscreenCanvas(2400,1500),x=c.getContext('2d');x.fillStyle='#4a5a48';x.fillRect(0,0,2400,1500);for(let k=0;k<9000;k++){const r=60*rnd(k+3)**4+2;x.fillStyle='hsl('+(60+rnd(k)*110)+','+(20+rnd(k+1)*35)+'%,'+(15+rnd(k+2)*50)+'%)';x.beginPath();x.ellipse(rnd(k+4)*2400,rnd(k+5)*1500,r,r*(.3+.7*rnd(k+6)),rnd(k+7)*7,0,7);x.fill();}return c;})();
const grain=(()=>{const c=new OffscreenCanvas(512,512),x=c.getContext('2d'),m=x.createImageData(512,512);for(let k=0;k<m.data.length;k+=4){m.data[k]=m.data[k+1]=m.data[k+2]=rnd(k)*255;m.data[k+3]=9;}x.putImageData(m,0,0);return c;})();
function film(c,i){const z=1+.12*Math.sin(i/90),w=2000/z,h=1125/z;c.drawImage(leaves,200+150*Math.sin(i/47),180+90*Math.cos(i/61),w,h,0,0,W,H);for(let k=0;k<14;k++){const x=(rnd(k+40)*W+i*(3+9*rnd(k+41)))%(W+300)-150,y=rnd(k+42)*H+40*Math.sin(i/15+k),r=30+90*rnd(k+43);c.drawImage(leaves,k*140,k*60,r*3,r*3,x-r,y-r,2*r,2*r);}const gx=Math.floor(rnd(i)*512),gy=Math.floor(rnd(i+9)*512);for(let y=-gy;y<H;y+=512)for(let x=-gx;x<W;x+=512)c.drawImage(grain,x,y);}
export const scenes={
 film:{draw:film,changed:()=>true},
 code:{draw:code,changed:i=>i===0||i%3===0||i%15===0},
 scroll:{draw:scroll,changed:i=>i===0||Math.round(scrollY(i))!==Math.round(scrollY(i-1))},
 app:{draw:app,changed:i=>{if(i===0||i%150===0)return true;const a=cursor(i),b=cursor(i-1);return a[0]!==b[0]||a[1]!==b[1];}},
 appcam:{draw:(c,i)=>{app(c,i);camera(c,i);},changed:()=>true},
 motion:{draw:motion,changed:()=>true}};
export function mark(c,i){for(let b=0;b<12;b++){c.fillStyle=(i>>b)&1?'#fff':'#000';c.fillRect(b*16,H-16,16,16);}}
