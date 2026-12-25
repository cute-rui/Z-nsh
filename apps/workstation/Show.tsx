import { AudioPlayer, cleanup, effect, Image, signal, View } from "nsh";

export const transitions = ["Standard", "Dissolve", "Wipe", "Random"];
export const tracks = ["Silent", "Tide", "Morning", "Custom"];

export function reveal(mode:string,elapsed:number) {
  const t=Math.max(0,Math.min(1,elapsed/650));
  const p=t*t*(3-2*t);
  return { opacity:mode==="Dissolve"?p:1, width:mode==="Wipe"?p:1 };
}

// Keep the developed image visible while decoding the incoming source. A wipe
// clips a fixed-size image, so the pixels do not stretch during the transition.
export function Projection(props:{src:string,mode:string,failed:()=>void}){
  const box=signal({width:1,height:1});
  const previous=signal("");
  const mask=signal({opacity:0,width:1});
  let timer:ReturnType<typeof setInterval>|undefined;
  let requested="";
  function cancel(){
    if(timer!==undefined)clearInterval(timer);
    timer=undefined;
  }
  effect(()=>{
    requested=props.src;
    cancel();
    mask.set({opacity:0,width:1});
  });
  function loaded(){
    cancel();
    const mode=!previous()?"Standard":props.mode==="Random"?transitions[Math.floor(Math.random()*3)]:props.mode;
    const start=Date.now();
    const incoming=requested;
    function tick(){
      if(incoming!==requested){cancel();return;}
      const frame=reveal(mode,Date.now()-start);
      mask.set(frame);
      if(frame.width===1&&frame.opacity===1){
        previous.set(incoming);
        cancel();
      }
    }
    timer=setInterval(tick,16);
    tick();
  }
  cleanup(cancel);
  return <View style={{flex:1,overflow:"hidden",backgroundColor:"#081315"}}
    onLayout={({bounds})=>box.set(bounds.size)}>
    {previous()?<Image src={previous()} style={{width:"100%",height:"100%",objectFit:"contain"}}/>:null}
    <View style={{position:"absolute",left:0,top:0,width:box().width*mask().width,height:box().height,
      opacity:mask().opacity,overflow:"hidden",backgroundColor:"#081315"}}>
      <Image src={props.src} onLoad={loaded} onError={props.failed}
        style={{flexShrink:0,width:box().width,height:box().height,objectFit:"contain"}}/>
    </View>
  </View>;
}

export function gain(start:number,elapsed:number,rising:boolean){
  return Math.min(0.55,Math.max(0,start+(rising?1:-1)*Math.max(0,elapsed)*0.55/1250));
}

export function soundtrack(failed:()=>void){
  let player:AudioPlayer|undefined;
  let active=false;
  let fade:ReturnType<typeof setInterval>|undefined;
  function clear(){
    if(fade!==undefined)clearInterval(fade);
    fade=undefined;
  }
  function dispose(){
    clear();
    active=false;
    const old=player;
    player=undefined;
    old?.dispose();
  }
  function ramp(rising:boolean){
    clear();
    const audio=player;
    if(!audio)return;
    const initial=audio.volume;
    const start=Date.now();
    fade=setInterval(()=>{
      if(player!==audio)return;
      audio.volume=gain(initial,Date.now()-start,rising);
      if(!rising&&audio.volume<=0)dispose();
      if(rising&&audio.volume>=0.55)clear();
    },40);
  }
  function start(url:string){
    dispose();
    if(!url){failed();return;}
    try{
      const audio=new AudioPlayer(url,{volume:0,loop:true});
      player=audio;active=true;
      const error=()=>{if(player===audio){dispose();failed();}};
      audio.on("error",error);
      audio.play().then(()=>{if(player===audio&&active)ramp(true);}).catch(error);
    }catch{dispose();failed();}
  }
  return { start, stop:()=>{active=false;ramp(false);}, dispose };
}
