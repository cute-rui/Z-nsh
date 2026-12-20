import { createAnimatedValue, effect, Image, pixelRatio, ShaderEffect, shadersAvailable, signal, Text, View } from "nsh";
import { t } from "./Messages";

type Item={name:string,before?:boolean,frame:{width:number,height:number,src:string}};
type Bounds={width:number,height:number};
export function cellLayout(count:number,box:Bounds){
  const columns=count>2||count===2&&box.width>=box.height?2:1;
  const rows=Math.ceil(Math.max(1,count)/columns);
  return {columns,width:Math.max(1,Math.floor(box.width/columns)),height:Math.max(1,Math.floor(box.height/rows))};
}
export function limitShift(offset:number,extent:number,viewport:number){
  const excess=Math.max(0,(extent-viewport)/2);
  return Math.min(excess,Math.max(-excess,offset));
}

// Preserve the image coordinate below the cursor as the scale changes.
export function shiftForScale(shift:number,anchor:number,ratio:number){
  return anchor+(shift-anchor)*ratio;
}

// This pass sees only display pixels. Never use it to infer sensor clipping
// or printer gamut. Absolute zoom and oversized views keep the native image.
const presentationShader = `
struct Uniforms { warn: f32, }
fn shade(uv: vec2f) -> vec4f {
  let c = sample_content(uv);
  let peak = max(max(c.r,c.g),c.b);
  if (uniforms.warn > 0.5 && c.a > 0.99) {
    if (peak >= 0.996) { return vec4f(1.0,0.18,0.07,1.0); }
    if (peak <= 0.004) { return vec4f(0.1,0.4,1.0,1.0); }
  }
  return c;
}
`;

export function fitsGpu(width:number,height:number,density:number){
  return density>0&&width>0&&height>0&&Math.max(width,height)*density<=4096;
}

// All viewports observe the same translation and magnification, including
// during a native pinch. Use one clipping rectangle per image.
export function Comparison(props:{items:Item[],zoom:string,touch?:boolean,plain?:boolean,reset?:number,gpu?:boolean,warn?:boolean}){
  const box=signal({width:1,height:1});
  const cell=()=>cellLayout(props.items.length,box());
  const scale=createAnimatedValue(1);
  const dx=createAnimatedValue(0),dy=createAnimatedValue(0);
  const width=()=>Math.max(1,cell().width-2);
  const height=()=>Math.max(1,cell().height-(props.plain?2:30));
  const ratio=(item:Item)=>props.zoom==="Fit"?
    Math.min(width()/item.frame.width,height()/item.frame.height):parseInt(props.zoom)/100;
  const accelerated=(item:Item)=>!!props.gpu&&props.zoom==="Fit"&&shadersAvailable()&&
    fitsGpu(item.frame.width*ratio(item),item.frame.height*ratio(item),pixelRatio());
  const label=(item:Item)=>t(item.before?"Before":"After")+"  ·  "+item.name;
  let factor=1,shiftX=0,shiftY=0,startX=0,startY=0;
  function position(z:number,x:number,y:number){
    factor=Math.max(1,Math.min(8,z));
    const w=Math.min(...props.items.map(v=>v.frame.width*ratio(v)));
    const h=Math.min(...props.items.map(v=>v.frame.height*ratio(v)));
    shiftX=limitShift(x,w*factor,width());
    shiftY=limitShift(y,h*factor,height());
    scale.set(factor);dx.set(shiftX);dy.set(shiftY);
  }
  effect(()=>{if((props.reset??0)>=0&&props.items.length)position(1,0,0);});
  function magnify(delta:number,point:{x:number,y:number}){
    if(props.touch||!Number.isFinite(delta))return;
    const next=Math.min(8,Math.max(1,factor*Math.max(0.5,Math.min(2,1+delta))));
    const anchorX=point.x%cell().width-width()/2;
    const anchorY=point.y%cell().height-height()/2-(props.plain?0:28);
    position(next,shiftForScale(shiftX,anchorX,next/factor),shiftForScale(shiftY,anchorY,next/factor));
  }
  let lastTap=0;
  return <View style={{flex:1,overflow:"hidden",backgroundColor:"#081315"}}
    onLayout={({bounds})=>box.set(bounds.size)}
    onPinch={props.touch?undefined:e=>magnify(e.delta,e.position)}
    onWheel={props.touch?undefined:e=>{
      const unit=e.deltaMode==="lines"?18:1;
      if(e.modifiers.control)magnify(-e.delta.y*unit/200,e.position);
      else position(factor,shiftX-e.delta.x*unit,shiftY-e.delta.y*unit);
    }}
    pinch={props.touch?{scale}:undefined} pan={props.touch?{x:dx,y:dy}:undefined}
    onPinchEnd={async()=>position(await scale.getValue(),await dx.getValue(),await dy.getValue())}
    onPanEnd={e=>position(factor,e.value?.x||0,e.value?.y||0)}
    onStartShouldSetResponder={()=>!props.touch}
    onResponderGrant={e=>{startX=e.locationX-shiftX;startY=e.locationY-shiftY;return true;}}
    onResponderMove={e=>{if(!props.touch)position(factor,e.locationX-startX,e.locationY-startY);}}>
    {props.items.map((item,i)=><View style={{position:"absolute",left:i%cell().columns*cell().width,
      top:Math.floor(i/cell().columns)*cell().height,width:width(),height:cell().height,overflow:"hidden"}}>
      {props.plain?null:<View style={{height:28,justifyContent:"center",paddingHorizontal:6}}>
        <Text style={{fontSize:13,color:"#e8f4f2"}}>{label(item)}</Text>
      </View>}
      <View style={{height:height(),width:width(),overflow:"hidden",alignItems:"center",justifyContent:"center"}}
        onPress={()=>{
          const now=Date.now();
          if(now-lastTap<300){position(factor===1?2.5:1,0,0);lastTap=0;}else lastTap=now;
        }}>
        <View role="image" accessibilityLabel={label(item)} style={{width:item.frame.width*ratio(item),
          height:item.frame.height*ratio(item),flexShrink:0,translate:[dx,dy],scale}}>
          {accelerated(item)?<ShaderEffect source={presentationShader} uniforms={{warn:props.warn?1:0}}
            style={{width:"100%",height:"100%"}}>
            <Image src={item.frame.src} style={{width:"100%",height:"100%",objectFit:"contain"}}/>
          </ShaderEffect>:<Image src={item.frame.src} style={{width:"100%",height:"100%",objectFit:"contain"}}/>}
          {props.warn&&!accelerated(item)?<View style={{position:"absolute",left:4,top:4,backgroundColor:"#081315",padding:4}}>
            <Text style={{fontSize:12,color:"#ffffff"}}>{t("Native preview · warnings off")}</Text>
          </View>:null}
        </View>
      </View>
    </View>)}
  </View>;
}
