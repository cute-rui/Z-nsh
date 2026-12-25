import { mount, View } from "nsh";
import { SyncPanel } from "sync-panel";

// Exercise the connected panel without reaching a provider or a real keyring.
function App() {
  let connected = true;
  const bridge = {
    command(request: string) {
      const {action} = JSON.parse(request);
      if (action === "disconnect") connected = false;
      if (!connected) return JSON.stringify({state:"Disconnected"});
      if (action !== "status" && action !== "poll") return "{}";
      return JSON.stringify({
        state:"Synced", revision:"1", root:"/Photos", media:"S3",
        report:{items:["Port.NEF"], online:["Port.NEF"], conflicts:[], trash:[],
                uploaded:0, downloaded:0, deferred:{}}
      });
    }
  };
  return <SyncPanel bridge={bridge}><View /></SyncPanel>;
}

mount(App);
