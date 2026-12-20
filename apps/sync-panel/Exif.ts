// Keep embedded GPS tags out of the displayed fields. The catalog resolves
// hidden and replaced positions before it sends the location to either UI.
export const exifGroups:Record<string,string[]>={
  Camera:["make","camera","serial","software","shot_at","width","height","orientation"],
  Optics:["lensMake","lens","focal","equivalent","digitalZoom","distance","focusRange"],
  Exposure:["program","mode","metering","compensation","aperture","exposure","iso","flash"],
  Rendering:["scene","whiteBalance","light","colorSpace","contrast","saturation","sharpness"],
  Location:["gps","heading"]
};

const captions:Record<string,string>={
  make:"Manufacturer",camera:"Camera model",serial:"Serial number",software:"Software",
  shot_at:"Capture time",width:"Width",height:"Height",orientation:"Orientation",
  lensMake:"Lens manufacturer",lens:"Lens model",focal:"Focal length",equivalent:"35 mm equivalent",
  digitalZoom:"Digital zoom",distance:"Subject distance",focusRange:"Focus range",
  program:"Exposure program",mode:"Exposure mode",metering:"Metering",compensation:"Exposure compensation",
  aperture:"Aperture",exposure:"Exposure time",iso:"ISO",flash:"Flash",scene:"Scene",
  whiteBalance:"White balance",light:"Light source",colorSpace:"Color space",
  contrast:"Contrast",saturation:"Saturation",sharpness:"Sharpness",gps:"GPS",heading:"Heading"
};
export function exifCaption(key:string){return captions[key] || key;}
export function degrees(gps:string){
  return gps.split(",").map(s=>(Number(s)/1e6).toFixed(6)+"°").join(", ");
}

type Photo = {exif?:Record<string,unknown>,location?:{gps?:string,heading?:number}|null};
export function exifField(f:Photo|undefined,k:string){
  if (k==="gps")return f?.location?.gps?degrees(f.location.gps):"";
  if (k==="heading")return f?.location?.heading!=null?f.location.heading.toFixed(1)+"°":"";
  if (!Object.prototype.hasOwnProperty.call(captions,k))return "";
  return String(f?.exif?.[k]??"");
}

