import { createAnimatedValue, effect, Image, safeAreaInsets, signal, Text, View } from "nsh";
import { Dialog } from "nsh/base";
import { Comparison, exifCaption, t } from "sync-panel";

export type PhotoFrame = {name: string, before?:boolean, frame: {src: string, width:number, height:number}};
type Metadata = Record<string,unknown>;
const text = {color: "#f4faf8",fontSize:14};
function Command(props:{name:string,press:()=>void}) {
  return <View role="button" focusable accessibilityLabel={t(props.name)} onPress={props.press} style={{minWidth:48,minHeight:48,paddingHorizontal:10,
    borderRadius:12,backgroundColor:"#1d3737",justifyContent:"center"}}>
    <Text style={text}>{t(props.name)}</Text>
  </View>;
}

export function PhotoDialog(props:{image:PhotoFrame,metadata:Metadata,close:()=>void,move:(step:number)=>void}) {
  const info=signal(false);
  const insets=safeAreaInsets();
  const box=signal({width:1,height:1});
  const scale=createAnimatedValue(1);
  const x=createAnimatedValue(0);
  const y=createAnimatedValue(0);
  let zoom=1;
  let last=0;
  const ratio=()=>Math.min(box().width/props.image.frame.width,box().height/props.image.frame.height);
  const clamp=(shift:number,size:number,limit:number)=>{
    const excess=Math.max(0,(size*zoom-limit)/2);
    return Math.min(excess,Math.max(-excess,shift));
  };
  function position(factor:number,dx=0,dy=0) {
    zoom=Math.min(6,Math.max(1,factor));
    scale.set(zoom);
    x.set(clamp(dx,props.image.frame.width*ratio(),box().width));
    y.set(clamp(dy,props.image.frame.height*ratio(),box().height));
  }
  effect(()=>{const name=props.image.name; if(name) position(1);});
  const lines=()=>[t("Preview")+"  "+props.image.frame.width+" × "+props.image.frame.height,...["camera","lens","shot_at","aperture","iso","exposure","focal","whiteBalance"]
    .filter(k=>props.metadata[k]!=null).map(k=>t(exifCaption(k))+"   "+String(props.metadata[k]))].join("\n");
  return <Dialog open animation="fade" statusBar={{foreground:"light"}} onOpenChange={({open})=>{if(!open) props.close();}}
    style={{flex:1,backgroundColor:"#081315",paddingTop:insets().top,paddingBottom:insets().bottom,
      paddingLeft:insets().left,paddingRight:insets().right}}>
    <View style={{flexDirection:"row",alignItems:"center",padding:8,gap:6}}>
      <View style={{flex:1}}><Text style={text}>{props.image.name}</Text></View>
      <Command name="EXIF" press={()=>info.set(!info())} />
      <Command name="Close" press={props.close} />
    </View>
    <View style={{flex:1,overflow:"hidden",alignItems:"center",justifyContent:"center"}}
      onLayout={({bounds})=>box.set({width:bounds.size.width,height:bounds.size.height})}
      pinch={{scale}} pan={{x,y}}
      onPinchEnd={async()=>position(await scale.getValue(),await x.getValue(),await y.getValue())}
      onPanEnd={e=>{
        const dx=e.value?.x || 0;
        const dy=e.value?.y || 0;
        if (zoom<=1 && Math.abs(dx)>Math.max(50,box().width*0.18) && Math.abs(dx)>Math.abs(dy)) {
          position(1); props.move(dx>0 ? -1 : 1);
        } else position(zoom,dx,dy);
      }}>
      <View role="image" accessibilityLabel={props.image.name} onPress={()=>{
        const now=Date.now();
        if(now-last<300) {position(zoom>1?1:2.5);last=0;} else last=now;
      }} style={{width:props.image.frame.width*ratio(),height:props.image.frame.height*ratio(),scale,translate:[x,y]}}>
        <Image src={props.image.frame.src} style={{width:"100%",height:"100%",objectFit:"contain"}} />
      </View>
      {info() ? <View style={{position:"absolute",left:10,right:10,bottom:10,pointerEvents:"none",padding:12,
        borderRadius:8, backgroundColor:"#142328e8"}}>
        <Text style={text}>{lines() || t("No EXIF data")}</Text>
      </View> : null}
    </View>
    <View style={{flexDirection:"row",justifyContent:"space-between",padding:8}}>
      <Command name="Previous" press={()=>props.move(-1)} />
      <Command name="Fit" press={()=>position(1)} />
      <Command name="Next" press={()=>props.move(1)} />
    </View>
  </Dialog>;
}


export function CompareDialog(props:{items:PhotoFrame[],close:()=>void}) {
  const insets=safeAreaInsets();
  const zoom=signal("Fit");
  const reset=signal(0);
  return <Dialog open animation="fade" statusBar={{foreground:"light"}} onOpenChange={({open})=>{if(!open) props.close();}}
    style={{flex:1,backgroundColor:"#081315",paddingTop:insets().top,paddingBottom:insets().bottom,
      paddingLeft:insets().left,paddingRight:insets().right}}>
    <Comparison items={props.items} reset={reset()} zoom={zoom()} touch/>
    <View style={{flexDirection:"row",justifyContent:"space-between",padding:8}}>
      <Command name="Fit" press={()=>{zoom.set("Fit");reset.set(reset()+1);}}/>
      <Command name="50%" press={()=>zoom.set("50%")}/>
      <Command name="Preview pixels" press={()=>zoom.set("100%")}/>
      <Command name="Close" press={props.close}/>
    </View>
  </Dialog>;
}
