import type { KeyEvent } from "nsh";

export type Binding = {action: string, key: string, run: () => void};
export type Keymap = Record<string,string>;

export function chord(e: KeyEvent): string {
  let key = e.key.toLowerCase();
  if (e.code?.startsWith("Digit")) key = e.code.slice(5);
  if (e.code?.startsWith("Key")) key = e.code.slice(3).toLowerCase();
  return [e.modifiers.platform || e.modifiers.control ? "ctrl" : "", e.modifiers.alt ? "alt" : "",
    e.modifiers.shift ? "shift" : "", key === " " ? "space" : key].filter(Boolean).join("+");
}
export function normalize(s: string) {
  const parts = s.toLowerCase().split("+").map(x => x.trim());
  const key = parts.pop() || "";
  const modifiers = ["ctrl","alt","shift"];
  if (parts.some(x => !modifiers.includes(x)) || modifiers.includes(key) ||
      !/^(?:[a-z0-9]|f(?:[1-9]|1[0-2])|arrow(?:up|down|left|right)|space|escape|enter|home|end|pageup|pagedown|backspace)$/.test(key)) {
    throw new Error("Use a key with optional Ctrl, Alt and Shift");
  }
  return [...modifiers.filter(k => parts.includes(k)), key].join("+");
}
export function bindings(commands: Binding[], map: Keymap) {
  const used = new Map<string,Binding>();
  for (const command of commands) {
    const key = normalize(map[command.action] || command.key);
    const conflict = used.get(key);
    if (conflict) throw new Error(key + " is already assigned to " + conflict.action);
    used.set(key, command);
  }
  return used;
}
