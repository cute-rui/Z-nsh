import { createAnimatedValue, effect, Image, signal, Text, View } from "nsh";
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

// All viewports observe the same translation and magnification, including
// during a native pinch. Use one clipping rectangle per image.
export function Comparison(props:{items:Item[],zoom:string,touch?:boolean,plain?:boolean,reset?:number}){
  const box=signal({width:1,height:1});
  const cell=()=>cellLayout(props.items.length,box());
  const scale=createAnimatedValue(1);
  const dx=createAnimatedValue(0),dy=createAnimatedValue(0);
  const width=()=>Math.max(1,cell().width-2);
  const height=()=>Math.max(1,cell().height-(props.plain?2:30));
  const ratio=(item:Item)=>props.zoom==="Fit"?
    Math.min(width()/item.frame.width,height()/item.frame.height):parseInt(props.zoom)/100;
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
          <Image src={item.frame.src} style={{width:"100%",height:"100%",objectFit:"contain"}}/>
        </View>
      </View>
    </View>)}
  </View>;
}
