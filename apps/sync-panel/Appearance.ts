import { resources, themeMode, restoreResources } from "./Resources";
import { colorScheme, locale, localeSettings, signal, Storage } from "nsh";

const day={
  surface:"#ffffff",background:"#edf4f0",inset:"#f2f6f4",line:"#cbd9d6",control:"#e4f0ec",selection:"#bbe7da",
  text:"#153632",muted:"#405d59",accent:"#086a61",active:"#086a61",onActive:"#ffffff",
  warning:"#75430c",danger:"#932e12",alert:"#ffe5dc",focus:"#885000"
};
const night={
  surface:"#182827",background:"#0d1918",inset:"#203734",line:"#49645f",control:"#284640",selection:"#325b54",
  text:"#f3fffc",muted:"#c3d9d4",accent:"#acecda",active:"#8ce3cc",onActive:"#092f25",
  warning:"#ffda90",danger:"#ffbea7",alert:"#592714",focus:"#fff0a1"
};
const strongDay={...day,text:"#000000",muted:"#111111",line:"#111111",accent:"#00352b",active:"#000000",control:"#eeeeee"};
const strongNight={...night,surface:"#000000",background:"#000000",text:"#ffffff",muted:"#ffffff",
  accent:"#ffffff",active:"#ffffff",onActive:"#000000",line:"#ffffff",selection:"#035b4c",control:"#1d2925"};
export const highContrast=signal(false);
let changes=0;
export function restoreContrast(){
  restoreResources();
  const revision=changes;
  Storage.getItem("display-contrast").then(value=>{
    if(revision===changes)highContrast.set(value==="high");
  }).catch(()=>{});
}
export function toggleContrast(){
  changes++;
  highContrast.set(!highContrast());
  Storage.setItem("display-contrast",highContrast()?"high":"default").catch(()=>{});
}
export function palette(){
  const dark=themeMode()==="Dark theme" || (themeMode()==="System theme" && colorScheme()==="dark");
  if(highContrast())return dark?strongNight:strongDay;
  const base=dark?night:day;
  switch(resources()?.accent){
    case "Indigo":return {...base,accent:dark?"#cdd3ff":"#343f93",active:dark?"#bdc6ff":"#414fa4",
      onActive:dark?"#151d4e":"#ffffff",selection:dark?"#303b67":"#dce2ff"};
    case "Amber":return {...base,accent:dark?"#ffd9a1":"#753c00",active:dark?"#ffce82":"#884500",
      onActive:dark?"#442300":"#ffffff",selection:dark?"#56411f":"#ffe3ba"};
    default:return base;
  }
}
export function focusRing(){
  return {borderWidth:2,borderColor:palette().focus};
}
export function byteSize(bytes:number){
  const power=Math.min(3,Math.floor(Math.log2(Math.max(1,bytes))/10));
  return new Intl.NumberFormat(locale(),{maximumFractionDigits:power?1:0}).format(bytes/1024**power)
    +" "+["B","KiB","MiB","GiB"][power];
}
export function distance(meters:number){
  const feet=localeSettings().measurementSystem!=="metric";
  return new Intl.NumberFormat(locale(),{maximumFractionDigits:1}).format(feet?meters/0.3048:meters)+(feet?" ft":" m");
}
export function dateTime(seconds:number){
  return new Intl.DateTimeFormat(locale(),{
    year:"numeric",month:"short",day:"numeric",hour:"2-digit",minute:"2-digit",second:"2-digit",
    timeZone:localeSettings().timeZone,hourCycle:localeSettings().hourCycle
  }).format(new Date(seconds*1000));
}
