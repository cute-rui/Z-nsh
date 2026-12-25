import { Canvas, signal, Text, View, type GestureResponderEvent } from "nsh";
import { focusRing, palette, t } from "sync-panel";

export type Point = [number,number];
const keys = ["curve","redCurve","greenCurve","blueCurve"];
const channels = ["RGB","Red","Green","Blue"];
const colors = ["#e1faf1","#ff8576","#8ceb99","#88bdff"];
const edge=210, pad=10;
const bound=(x:number)=>Math.max(0,Math.min(1,x));
const neutral=():Point[]=>[[0,0],[1,1]];

export function moveKnot(points:Point[],i:number,x:number,y:number):Point[]{
  if(i<0 || i>=points.length)return points;
  const left=i===0?0:points[i-1][0]+1/65535;
  const right=i===points.length-1?1:points[i+1][0]-1/65535;
  const updated=points.slice();
  updated[i]=[left>right?points[i][0]:Math.max(left,Math.min(right,x)),bound(y)];
  return updated;
}
export function insertKnot(points:Point[],point:Point):Point[]{
  if(points.length>=16||points.some(p=>Math.abs(point[0]-p[0])<1/65535))return points;
  return [...points,point].sort((a,b)=>a[0]-b[0]);
}
const row={flexDirection:"row" as const,flexWrap:"wrap" as const,gap:5};
function Control(props:{label:string,action:()=>void,active?:boolean}){
  return <View focusable focusVisibleStyle={focusRing()} role="button" accessibilityLabel={t(props.label)}
    onPress={props.action} style={{borderRadius:6,paddingHorizontal:9,paddingVertical:7,
      backgroundColor:props.active?palette().active:palette().control}}>
    <Text style={{fontSize:13,color:props.active?palette().onActive:palette().text}}>{t(props.label)}</Text>
  </View>;
}
export function CurveEditor(props:{adjust:Record<string,any>,selection:string,save:(key:string,value:Point[]|null)=>void}){
  const channel=signal(0), selected=signal(0);
  const draft=signal<Point[]|null>(null);
  const which=()=>keys[channel()];
  const original=():Point[]=>{
    const list=props.adjust[which()];
    return Array.isArray(list)&&list.length?list:neutral();
  };
  const points=()=>draft()||original();
  const supported=()=>points().length<=16&&points().every(p=>Array.isArray(p)&&p.length===2
    &&p.every(n=>Number.isFinite(n)&&n>=0&&n<=1));
  const index=()=>Math.max(0,Math.min(points().length-1,selected()));
  const current=()=>points()[index()];
  const point=(e:GestureResponderEvent):Point=>[bound((e.locationX-pad)/edge),1-bound((e.locationY-pad)/edge)];
  const shift=(x:number,y:number)=>props.save(which(),moveKnot(points(),index(),current()[0]+x/255,current()[1]+y/255));
  let target="";
  function start(e:GestureResponderEvent){
    target=props.selection;
    const p=point(e);
    const base=original();
    let near=0;
    const distance=(k:Point)=>Math.hypot(k[0]-p[0],k[1]-p[1])*edge;
    base.forEach((k,i)=>{if(distance(k)<distance(base[near]))near=i;});
    if(distance(base[near])<=11){
      selected.set(near);draft.set(base);
    }else{
      const next=insertKnot(base,p);
      if(next!==base){selected.set(next.indexOf(p));draft.set(next);}
    }
    return true;
  }
  function drag(e:GestureResponderEvent){
    if(draft())draft.set(moveKnot(points(),index(),...point(e)));
  }
  function end(){
    const next=draft();
    draft.set(null);
    if(next&&next!==original()&&target===props.selection)props.save(which(),next);
  }
  function add(){
    const base=points();
    const gaps=[0,...base.map(k=>k[0]),1];
    let best=1;
    for(let i=2;i<gaps.length;i++)if(gaps[i]-gaps[i-1]>gaps[best]-gaps[best-1])best=i;
    const point:Point=[(gaps[best-1]+gaps[best])/2,((base[best-2]?.[1]??0)+(base[best-1]?.[1]??1))/2];
    const added=insertKnot(base,point);
    if(added!==base){selected.set(added.indexOf(point));props.save(which(),added);}
  }
  return <View style={{gap:8}}>
    <View style={row}>{channels.map((label,i)=><Control label={label} active={channel()===i}
      action={()=>{draft.set(null);channel.set(i);selected.set(0);}}/>)}</View>
    {supported()?<View style={{gap:8}}>
      <Canvas style={{width:edge+pad*2,height:edge+pad*2,backgroundColor:"#14222b",borderRadius:8}}
        onStartShouldSetResponder={()=>true} onResponderGrant={start} onResponderTerminationRequest={()=>false}
        onResponderMove={drag} onResponderRelease={end} onResponderTerminate={()=>draft.set(null)}
        draw={cx=>{
          const x=(k:Point)=>pad+k[0]*edge, y=(k:Point)=>pad+(1-k[1])*edge;
          cx.lineWidth=1;cx.strokeStyle="#41525c";cx.beginPath();
          for(let i=0;i<=4;i++){
            const p=pad+i*edge/4;
            cx.moveTo(p,pad);cx.lineTo(p,pad+edge);cx.moveTo(pad,p);cx.lineTo(pad+edge,p);
          }
          cx.moveTo(pad,pad+edge);cx.lineTo(pad+edge,pad);cx.stroke();
          const list=points();
          cx.strokeStyle=colors[channel()];cx.lineWidth=2;cx.beginPath();cx.moveTo(pad,y(list[0]));
          for(const p of list)cx.lineTo(x(p),y(p));
          cx.lineTo(pad+edge,y(list[list.length-1]));cx.stroke();
          list.forEach((p,i)=>{
            cx.fillStyle=i===index()?"#ffcf62":colors[channel()];
            cx.beginPath();cx.arc(x(p),y(p),i===index()?6:4,0,2*Math.PI);cx.fill();
          });
        }}/>
      <Text style={{fontSize:14,color:palette().text}}>{(index()+1)+" / "+points().length+"    ·    "+
        Math.round(current()[0]*255)+"  →  "+Math.round(current()[1]*255)}</Text>
      <View style={row}>
        <Control label="Previous" action={()=>selected.set((index()+points().length-1)%points().length)}/>
        <Control label="Next" action={()=>selected.set((index()+1)%points().length)}/>
        {points().length<16?<Control label="Add point" action={add}/>:null}
        {points().length>1?<Control label="Delete point" action={()=>{
          const i=index();selected.set(Math.max(0,i-1));props.save(which(),points().filter((_,j)=>j!==i));
        }}/>:null}
      </View>
      <View style={row}>
        <Control label="In −" action={()=>shift(-1,0)}/><Control label="In +" action={()=>shift(1,0)}/>
        <Control label="Out −" action={()=>shift(0,-1)}/><Control label="Out +" action={()=>shift(0,1)}/>
      </View>
      <Text style={{fontSize:13,color:palette().muted}}>{t("Drag points or tap the grid to add one. Save curves with an adjustment set.")}</Text>
    </View>:<Text style={{fontSize:13,color:palette().muted}}>{t("This curve uses a different range. Edit its values in Advanced.")}</Text>}
    <Control label="Reset channel" action={()=>{selected.set(0);draft.set(null);props.save(which(),null);}}/>
  </View>;
}
