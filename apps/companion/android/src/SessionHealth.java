package org.znsh.radio;

import android.app.ActivityManager;
import android.app.ApplicationExitInfo;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.os.Process;
import org.json.JSONObject;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** One observation per previously opted-in app process, never per Activity. */
final class SessionHealth {
    private static final ExecutorService io=Executors.newSingleThreadExecutor();
    private static final String STORE="znsh-exits-v1";
    private static boolean active;
    private static long generation;
    private static String view="{}";

    static synchronized String read(Context app,boolean enabled,boolean clear) {
        if(Build.VERSION.SDK_INT<30)return "{}";
        if(active==enabled&&!clear&&generation!=0)return view;
        active=enabled;
        long id=++generation;
        view="{}";
        io.execute(()->{
            try {
                SharedPreferences state=app.getSharedPreferences(STORE,Context.MODE_PRIVATE);
                if((clear||!enabled)&&!state.edit().clear().commit())return;
                if(!enabled)return;
                String current=observe(app,state);
                synchronized(SessionHealth.class) {
                    if(id==generation)view=current;
                }
            }catch(Exception ignored) {
                // Missing OS data must never be represented as a successful session.
            }
        });
        return view;
    }

    private static String observe(Context app,SharedPreferences state)throws Exception{
        long now=System.currentTimeMillis();
        int pid=Process.myPid();
        long birth=Process.getStartElapsedRealtime();
        int previous=state.getInt("pid",0);
        int known=state.getInt("known",0);
        int crashes=state.getInt("crashes",0);
        int anrs=state.getInt("anrs",0);
        int missing=state.getInt("missing",0);
        if(previous!=pid || state.getLong("birth",-1)!=birth) {
            if(previous!=0) {
                int reason=ApplicationExitInfo.REASON_UNKNOWN;
                long last=state.getLong("enabledAt",Long.MAX_VALUE);
                ActivityManager manager=app.getSystemService(ActivityManager.class);
                try {
                    for(ApplicationExitInfo info:manager.getHistoricalProcessExitReasons(null,previous,8)){
                        if(info.getPid()!=previous || !app.getPackageName().equals(info.getProcessName())
                            || info.getTimestamp()<last || info.getTimestamp()>now)continue;
                        reason=info.getReason();
                        break;
                    }
                }catch(RuntimeException ignored){}
                if(reason==ApplicationExitInfo.REASON_UNKNOWN)missing++;
                else {
                    known++;
                    if(reason==ApplicationExitInfo.REASON_CRASH || reason==ApplicationExitInfo.REASON_CRASH_NATIVE)crashes++;
                    if(reason==ApplicationExitInfo.REASON_ANR)anrs++;
                }
            }
            if(!state.edit().putLong("birth",birth).putInt("pid",pid).putLong("enabledAt",now)
                .putInt("known",known).putInt("crashes",crashes).putInt("anrs",anrs)
                .putInt("missing",missing).commit())return "{}";
        }
        return new JSONObject().put("known",known).put("crashes",crashes)
            .put("anrs",anrs).put("missing",missing).toString();
    }
}
