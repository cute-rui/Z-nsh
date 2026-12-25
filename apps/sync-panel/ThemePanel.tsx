import { Image, Picker, signal, Text, View } from "nsh";
import { changeResources, modes, parsePack, mergePack, resources, themeMode, type Pack } from "./Resources";
import { palette, focusRing } from "./Appearance";
import { t } from "./Messages";

function Choose(props:{text:string,press:()=>void,active?:boolean}){
  return <View role="button" focusable focusVisibleStyle={focusRing()} accessibilityLabel={t(props.text)}
    onPress={props.press} accessibilityState={{pressed:!!props.active}}
    style={{borderRadius:7,minHeight:48,minWidth:48,maxWidth:"100%",paddingHorizontal:10,justifyContent:"center",
      backgroundColor:props.active?palette().active:palette().control}}>
    <Text style={{fontSize:13,color:props.active?palette().onActive:palette().text}}>{t(props.text)}</Text>
  </View>;
}
export function ThemePanel(){
  const draft=signal<Pack|null>(null);
  const error=signal("");
  async function read(){
    draft.set(null);error.set("");
    try{
      const [file]=await Picker.pickFiles({filters:[{name:"JSON",extensions:["json"]}],maxSize:524288});
      if(!file)return;
      if(!file.file)throw new Error();
      draft.set(parsePack(await file.file.text()));
    }catch{error.set("Invalid appearance pack");}
  }
  function save(mode:string,pack:Pack|null){
    draft.set(null);error.set("");
    changeResources(mode,pack).catch(()=>error.set("Could not save display settings"));
  }
  function update(){
    const active=resources(), next=draft();
    if(!active||!next)return;
    try { save(themeMode(),mergePack(active,next)); }
    catch { error.set("Combined pack exceeds 512 KiB. Replace the current pack or choose a smaller update."); }
  }
  const row={flexDirection:"row" as const,gap:6,flexWrap:"wrap" as const};
  return <View style={{gap:7}}>
    <View style={row}>{modes.map(m=><Choose text={m} active={themeMode()===m} press={()=>save(m,resources())}/>)}</View>
    {resources()?<Text style={{color:palette().text}}>{resources()!.name}</Text>:null}
    <View style={row}>
      <Choose text="Load appearance pack" press={read}/>
      {resources()?<Choose text="Remove pack" press={()=>save(themeMode(),null)}/>:null}
    </View>
    {draft()?<View style={{gap:7}}>
      <Text style={{color:palette().text}}>{draft()!.name+(draft()!.accent?" · "+draft()!.accent:"")}</Text>
      {Object.entries(draft()!.translations||{}).map(([locale,table])=><View style={{gap:3}}>
        <Text style={{color:palette().text}}>{locale}</Text>
        {Object.entries(table).map(([label,value])=><Text style={{color:palette().muted}}>{label+" → "+value}</Text>)}
      </View>)}
      <View style={row}>{Object.entries(draft()!.icons||{}).map(([label,png])=>
        <Image accessibilityLabel={label} style={{width:24,height:24}} src={"data:image/png;base64,"+png}/>)}</View>
      {resources()?<Text style={{color:palette().muted}}>{t("Merge keeps existing translations, icons and colors unless this file replaces them.")}</Text>:null}
      <View style={row}>
        {resources()?<Choose text="Merge changes" active press={update}/>:null}
        <Choose text={resources()?"Replace pack":"Apply pack"} active={!resources()} press={()=>save(themeMode(),draft())}/>
        <Choose text="Cancel" press={()=>draft.set(null)}/>
      </View>
    </View>:null}
    {error()?<Text style={{color:palette().danger}}>{t(error())}</Text>:null}
  </View>;
}
