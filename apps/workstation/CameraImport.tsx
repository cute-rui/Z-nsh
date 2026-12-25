import { CameraImport } from "workstation-render";
import { Image, signal, Text, View } from "nsh";
import { Input } from "nsh/base";
import { byteSize, focusRing, palette, t } from "sync-panel";

type RecordMap=Record<string,any>;
type Photo={handle:number,name:string,bytes:number,protected:boolean};
type Endpoint={name:string,host:string,port:number};
const row={flexDirection:"row" as const,gap:6,alignItems:"center" as const,flexWrap:"wrap" as const};
const note=()=>({fontSize:13,color:palette().muted});
function Action(props:{text:string,press:()=>void,active?:boolean}){
  return <View role="button" focusable focusVisibleStyle={focusRing()} accessibilityLabel={t(props.text)}
    onPress={props.press} style={{padding:8,maxWidth:"100%",borderRadius:6,backgroundColor:props.active?palette().active:palette().control}}>
    <Text style={{color:props.active?palette().onActive:palette().text,fontSize:13}}>{t(props.text)}</Text>
  </View>;
}
function Field(props:{label:string,value:string,set:(s:string)=>void}){
  return <View style={{gap:4}}>
    <Text style={note()}>{t(props.label)}</Text>
    <Input accessibilityLabel={t(props.label)} autoCorrect={false} autoCapitalize="none" value={props.value}
      onChange={({value})=>props.set(value)} style={{fontSize:14,padding:8,borderRadius:5,backgroundColor:palette().inset,color:palette().text}}/>
  </View>;
}

// The worker belongs to the library window. Closing the Import panel leaves
// downloads running, while changing libraries releases the previous camera.
export function cameraSession(root:()=>string,refresh:()=>void) {
  const worker=new CameraImport();
  const host=signal(""), port=signal("15740"), name=signal(""), reserve=signal("512");
  const session=signal<RecordMap>({}), files=signal<Photo[]>([]), thumbs=signal<RecordMap>({});
  const chosen=signal<number[]>([]), status=signal(""), progress=signal(""), error=signal("");
  const devices=signal<Endpoint[]>([]), scanning=signal(false), expanded=signal(false);
  let library="", pending:RecordMap|null=null, dirty=false;
  function send(action:string,options:RecordMap={}){
    const message=worker.command(JSON.stringify({action,...options}));
    error.set(message);
    return !message;
  }
  function release(){
    if(library||pending)send("disconnect");
    pending=null;library="";dirty=false;
    chosen.set([]);files.set([]);thumbs.set({});session.set({});
    status.set("");progress.set("");host.set("");name.set("");error.set("");
  }
  function open(){
    expanded.set(!expanded());
    if(!expanded()||library===root())return;
    if(root())send("init",{root:root()});
  }
  function select(item:Endpoint){
    name.set(item.name);host.set(item.host);port.set(String(item.port));
  }
  function connect(options:RecordMap){
    if(!root()){error.set("Open a library first");return;}
    if(library===root())send("connect",options);
    else {pending=options;if(!send("init",{root:root()}))pending=null;}
  }
  const selectedBytes=()=>files().filter(f=>chosen().includes(f.handle)).reduce((n,f)=>n+f.bytes,0);
  const queue=()=>session().queue;
  function poll(){
    if(scanning()){
      const found=worker.command("discovery");
      if(found){
        const event=JSON.parse(found);
        scanning.set(false);devices.set(event.devices||[]);
        if(event.error)error.set(event.error);
        else if(!event.devices.length)status.set("No cameras found. Enter an address.");
      }
    }
    for(let i=0;i<12;i++){
      const raw=worker.command("poll");
      if(!raw)break;
      const data=JSON.parse(raw);
      if(data.error){error.set(data.error);progress.set("");pending=null;continue;}
      if(data.root){
        if(data.root!==root()){release();continue;}
        library=data.root;
        if(pending){send("connect",pending);pending=null;}
      }
      if(data.status)status.set(data.status);
      if(data.connected===false){
        chosen.set([]);files.set([]);thumbs.set({});progress.set("");
        session.set({cameras:session().cameras});
      }
      if(data.files){files.set(data.files);thumbs.set({});chosen.set([]);}
      if(data.preview){thumbs.set({...thumbs(),[data.handle]:data.preview});continue;}
      if(data.file){progress.set(data.file+"  "+byteSize(data.received)+" / "+byteSize(data.bytes));continue;}
      if(data.downloaded){progress.set("");dirty=true;}
      if(data.clear_progress||data.queue?.paused)progress.set("");
      if(data.cameras||data.connected||data.queue||data.files)session.set({...session(),...data});
      if(data.connected===true&&library===root())send("browse",{offset:0});
    }
    if(dirty&&library===root()&&(!queue()?.pending.length||queue()?.paused)){
      dirty=false;refresh();
    }
  }
  const keyList=()=>Object.keys(session().cameras||{}).filter(k=>session().cameras[k]?.address);
  const pendingFiles=():Photo[]=>queue()?.pending||[];
  function pane(){
    return <View style={{gap:8}}>
      <Action text="Import from a Wi-Fi camera" active={expanded()} press={open}/>
      {expanded()?<View style={{gap:8}}>
        <Text style={note()}>{t("Enable PTP/IP on a trusted network. Selected originals go to Pictures/Z-nsh in this library.")}</Text>
        {status()?<Text style={note()}>{t(status())}</Text>:null}
        {error()?<Text style={{fontSize:13,color:palette().danger}}>{t(error())}</Text>:null}
        {!session().connected?<View style={{gap:7}}>
          <Action text={scanning()?"Searching…":"Find on Wi-Fi"} press={()=>{
            if(scanning())return;
            const issue=worker.command("discover");
            error.set(issue);devices.set([]);status.set("");scanning.set(!issue);
          }}/>
          {devices().map(d=><Action text={d.name+"  ·  "+d.host+"  "+d.port} press={()=>select(d)}/>)}
          <Field label="Camera name" value={name()} set={name.set}/>
          <Field label="Camera IP address" value={host()} set={host.set}/>
          <Field label="PTP port" value={port()} set={port.set}/>
          <Action text="Connect camera" active press={()=>connect({host:host().trim(),port:Number(port()),name:name().trim()})}/>
          {keyList().map(id=><View style={{gap:6}}>
            <Text style={note()}>{session().cameras[id].alias+"  ·  "+session().cameras[id].address}</Text>
            <View style={row}>
              <Action text="Reconnect" press={()=>connect({id})}/>
              <Action text="Forget" press={()=>send("forget",{id})}/>
            </View>
          </View>)}
        </View>:<View style={{gap:8}}>
          <Text style={note()}>{session().info?.model+"  ·  "+session().address}</Text>
          <View style={row}>
            <Action text="Disconnect" press={()=>send("disconnect")}/>
            <Action text="Refresh card" press={()=>send("browse",{offset:0})}/>
          </View>
          {queue()?<View style={{gap:7}}>
            <Text style={note()}>{t("Pending")+"  "+pendingFiles().length+"  ·  "+t("Failed")+"  "+queue().failed.length}</Text>
            {progress()?<Text style={note()}>{progress()}</Text>:null}
            <View style={row}>
              {pendingFiles().length?<Action text={queue().paused?"Resume":"Pause"} press={()=>send(queue().paused?"resume":"pause")}/>:null}
              {queue().failed.length?<Action text="Retry" press={()=>send("retry")}/>:null}
            </View>
            {pendingFiles().slice(0,4).map(f=><View style={row}>
              <Text style={note()}>{f.name}</Text>
              <Action text="Cancel" press={()=>send("cancelFile",{handle:f.handle})}/>
            </View>)}
          </View>:null}
          <Field label="Minimum free space after download · MiB" value={reserve()} set={reserve.set}/>
          <Text style={note()}>{t("On card")+"  "+(session().total||0)+"  ·  "+t("Selected")+"  "+chosen().length+"  ·  "+byteSize(selectedBytes())}</Text>
          <View style={row}>
            <Action text="Select page" press={()=>chosen.set(files().map(f=>f.handle))}/>
            <Action text="Clear" press={()=>chosen.set([])}/>
            {session().offset>0?<Action text="Previous" press={()=>send("browse",{offset:session().offset-24})}/>:null}
            {session().offset+24<session().total?<Action text="Next" press={()=>send("browse",{offset:session().offset+24})}/>:null}
          </View>
          {chosen().length?<Action text="Download selection" active press={()=>{
            if(send("download",{ids:chosen(),reserve:Number(reserve())}))chosen.set([]);
          }}/>:null}
          {files().map(f=><View style={row}>
            {thumbs()[f.handle]?<Image src={thumbs()[f.handle]} style={{width:58,height:48,objectFit:"contain"}}/>:null}
            <Action text={f.name+"  "+byteSize(f.bytes)} active={chosen().includes(f.handle)}
              press={()=>chosen.set(chosen().includes(f.handle)?chosen().filter(n=>n!==f.handle):[...chosen(),f.handle])}/>
          </View>)}
        </View>}
      </View>:null}
    </View>;
  }
  return {release,poll,pane};
}
