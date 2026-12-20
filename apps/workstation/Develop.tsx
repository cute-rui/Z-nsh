import { Image, signal, View, type GestureResponderEvent } from "nsh";

type Point = [number, number];
type Frame = { src:string, width:number, height:number };
type Mark = {type:string,geometry:Record<string,unknown>,params:Record<string,unknown>};

// These are editable starting points for working RGB, independent of a camera
// model. The persisted numbers keep a document stable across UI languages.
export const temperatures:Record<string,[number,number]>={
  "Incandescent":[3000,0],"Sodium":[2600,14],"Daylight":[5200,0],"Cloudy":[6000,0],
  "Shade":[8000,0],"Flash":[5500,0],"Underwater":[9400,21],
  "Fluorescent 1":[2700,18],"Fluorescent 2":[3000,16],"Fluorescent 3":[3700,14],
  "Fluorescent 4":[4200,18],"Fluorescent 5":[5000,15],"Fluorescent 6":[6500,12],"Fluorescent 7":[7200,8],
  "High CRI 1":[3000,5],"High CRI 2":[3500,4],"High CRI 3":[4200,6],
  "High CRI 4":[5000,3],"High CRI 5":[6500,4],
};
export const automatic=["Auto 0","Auto 1","Auto 2","Natural light auto"];

export function dimensions(frame:Frame,zoom:string,fitWidth:number):Point{
  const ratio=zoom==="Fit"?Math.min(fitWidth/frame.width,520/frame.height):parseInt(zoom)/100;
  return [frame.width*ratio,frame.height*ratio];
}
export function stroke(type:string,path:Point[],width:number,height:number,radius:number,exposure:number,opacity:number):Mark {
  const [x,y]=path[0];
  const geometry:Record<string,unknown>={x,y,radius,unit:"short"};
  if(type==="gradient"){
    const [endX,endY]=path[path.length-1];
    const dx=(endX-x)*width,dy=(endY-y)*height;
    const distance=Math.hypot(dx,dy);
    geometry.dx=distance>1?dx/distance:1;
    geometry.dy=distance>1?dy/distance:0;
    if(distance>1)geometry.radius=Math.min(2,distance/Math.min(width,height));
  }
  if(["brush","heal","soften"].includes(type))geometry.points=path;
  return {type,geometry,params:{exposure,opacity}};
}

export function DevelopCanvas(props:{
  frame:Frame,zoom:string,fitWidth:number,mode:string,
  proposals?:{x:number,y:number,radius:number}[],
  radius:number,exposure:number,opacity:number,
  sample:(x:number,y:number)=>void,paint:(item:Mark)=>void
}){
  const w=()=>dimensions(props.frame,props.zoom,props.fitWidth)[0];
  const h=()=>dimensions(props.frame,props.zoom,props.fitWidth)[1];
  const path=signal<Point[]>([]);
  const clamp=(v:number)=>Math.min(1,Math.max(0,v));
  const point=(e:GestureResponderEvent):Point=>[clamp(e.locationX/w()),clamp(e.locationY/h())];
  function move(e:GestureResponderEvent){
    const previous=path();
    if(!previous.length)return;
    const p=point(e);
    if(["brush","heal","soften"].includes(props.mode)){
      const last=previous[previous.length-1];
      if(Math.hypot((last[0]-p[0])*w(),(last[1]-p[1])*h())<2)return;
      const kept=previous.length>=128?previous.filter((_,i)=>i%2===0):previous;
      path.set([...kept,p]);
    } else path.set(props.mode==="gradient"?[previous[0],p]:[p]);
  }
  function finish(e:GestureResponderEvent){
    move(e);
    const points=path();path.set([]);
    if(!points.length || !props.mode)return;
    if(props.mode==="sample"){props.sample(...points[0]);return;}
    props.paint(stroke(props.mode,points,w(),h(),props.radius,props.exposure,props.opacity));
  }
  const radius=()=>props.mode==="sample"||props.mode==="gradient"?5:Math.min(w(),h())*props.radius;
  return <View style={{width:w(),height:h(),overflow:"hidden"}}
    onStartShouldSetResponder={()=>!!props.mode}
    onResponderGrant={e=>{path.set([point(e)]);return true;}}
    onResponderTerminationRequest={()=>false}
    onResponderMove={move}
    onResponderRelease={finish}
    onResponderTerminate={()=>path.set([])}>
    <Image src={props.frame.src} style={{pointerEvents:"none",width:w(),height:h(),objectFit:"contain"}}/>
    {(props.proposals||[]).map(eye=>{
      const r=Math.max(6,eye.radius*Math.min(w(),h()));
      return <View style={{pointerEvents:"none",position:"absolute",left:eye.x*w()-r,top:eye.y*h()-r,
        width:2*r,height:2*r,borderRadius:r,borderWidth:2,borderColor:"#ffde61"}}/>;
    })}
    {path().map(p=><View style={{pointerEvents:"none",position:"absolute",
      left:p[0]*w()-radius(),top:p[1]*h()-radius(),width:radius()*2,height:radius()*2,
      borderRadius:radius(),borderWidth:1,borderColor:"#ffffff",backgroundColor:"#10c9b23b"}}/>)}
  </View>;
}
