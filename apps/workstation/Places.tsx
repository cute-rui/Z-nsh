import { Canvas, Scroll, signal, Text, View } from "nsh";
import { t } from "sync-panel";
import { land } from "./Land";

type Marker={id:number,lat:number,lon:number,count:number};
type Entry={path:string,index:number,gps:string};
export type PlacesPage={markers:Marker[],entries:Entry[],placed:number,total:number,offset:number,selected:number|null};
const line={flexDirection:"row" as const,flexWrap:"wrap" as const,gap:7};
const caption={fontSize:13,color:"#d2e5e2"};
export function degrees(gps:string){
  return gps.split(",").map(s=>(Number(s)/1e6).toFixed(6)+"°").join(", ");
}
function PlaceButton(p:{text:string,active?:boolean,press:()=>void}){
  return <View role="button" focusable focusVisibleStyle={{borderColor:"#ffe297",borderWidth:2}} accessibilityLabel={p.text} onPress={p.press} style={{backgroundColor:p.active?"#087469":"#294444",padding:9,borderRadius:6}}>
    <Text style={{color:"#ffffff",fontSize:14}}>{p.text}</Text>
  </View>;
}

export function Places(props:{data:PlacesPage,load:(id:number|null,offset:number)=>void,open:(path:string,index:number)=>void}){
  const width=signal(0);
  const current=()=>props.data.markers.find(m=>m.id===props.data.selected);
  const radius=(n:number)=>Math.min(20,10+Math.log2(n));
  const x=(m:Marker,w:number)=>Math.max(14,Math.min(w-14,(m.lon+180)*w/360));
  const y=(m:Marker,h:number)=>Math.max(14,Math.min(h-14,(90-m.lat)*h/180));
  const label=(m:Marker)=>m.lat.toFixed(2)+"°, "+m.lon.toFixed(2)+"°  ·  "+m.count;
  function pick(px:number,py:number){
    const w=width();
    let nearest=Infinity,found:number|null=null;
    for(const m of props.data.markers){
      const d=Math.hypot(x(m,w)-px,y(m,w/2)-py);
      if(d<=radius(m.count)+6&&d<nearest){found=m.id;nearest=d;}
    }
    props.load(found,0);
  }
  return <Scroll style={{flex:1}}>
    <View style={{gap:10}}>
      <Text style={caption}>{t("Photos with location")+"  "+props.data.placed+" / "+props.data.total}</Text>
      <Canvas style={{width:"100%",aspectRatio:2,borderRadius:9,backgroundColor:"#204044"}}
        onLayout={({bounds})=>width.set(bounds.size.width)}
        onStartShouldSetResponder={()=>true} onResponderGrant={()=>true}
        onResponderRelease={e=>pick(e.locationX,e.locationY)}
        draw={(cx,{width:w,height:h})=>{
          cx.fillStyle="#61968b";
          for(const ring of land){
            cx.beginPath();
            cx.moveTo((ring[0]+1800)*w/3600,(900-ring[1])*h/1800);
            for(let i=2;i<ring.length;i+=2) cx.lineTo((ring[i]+1800)*w/3600,(900-ring[i+1])*h/1800);
            cx.closePath();cx.fill();
          }
          cx.textAlign="center";cx.textBaseline="middle";cx.font="600 12px system-ui";
          for(const m of props.data.markers){
            const px=x(m,w),py=y(m,h);
            cx.fillStyle=m.id===props.data.selected?"#ffe093":"#f6faf8";
            cx.beginPath();cx.arc(px,py,radius(m.count),0,2*Math.PI);cx.fill();
            cx.fillStyle="#193531";cx.fillText(String(m.count),px,py,radius(m.count)*1.8);
          }
        }}/>
      {!props.data.placed?<Text style={caption}>{t("No coordinates in these results")}</Text>:null}
      {current()?<View style={{gap:8}}>
        <View style={line}>
          <PlaceButton text={t("All regions")} press={()=>props.load(null,0)}/>
          {props.data.offset>0?<PlaceButton text={t("Previous")} press={()=>props.load(props.data.selected,props.data.offset-48)}/>:null}
          {props.data.offset+48<current()!.count?<PlaceButton text={t("Next")} press={()=>props.load(props.data.selected,props.data.offset+48)}/>:null}
        </View>
        <Text style={caption}>{label(current()!)}</Text>
        {props.data.entries.map(e=><PlaceButton text={e.path+"   ·   "+degrees(e.gps)} press={()=>props.open(e.path,e.index)}/>)}
      </View>:<View style={line}>
        {props.data.markers.map(m=><PlaceButton text={label(m)} press={()=>props.load(m.id,0)}/>)}
      </View>}
      <Text style={caption}>{"Natural Earth  ·  1:110m"}</Text>
    </View>
  </Scroll>;
}
