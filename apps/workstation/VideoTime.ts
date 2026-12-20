export function timecode(seconds: number): string {
  const ms = Math.round(Math.max(0, seconds) * 1000);
  const pad = (n:number) => String(n).padStart(2, "0");
  return [Math.floor(ms/3600000), Math.floor(ms/60000)%60, Math.floor(ms/1000)%60]
    .map(pad).join(":") + "." + String(ms%1000).padStart(3,"0");
}

export function scrub(x:number, width:number, duration:number) {
  return width > 0 ? Math.max(0, Math.min(1, x / width)) * duration : 0;
}

