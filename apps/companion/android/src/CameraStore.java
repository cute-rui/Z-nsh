package org.znsh.radio;

import android.content.Context;
import androidx.annotation.NonNull;
import androidx.room.*;
import androidx.room.migration.Migration;
import androidx.sqlite.db.SupportSQLiteDatabase;
import java.util.*;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** Private per-install camera state. Only the camera worker can invoke this bridge.
 * The shared catalog continues to own local files, edits and workstation exports. */
@Database(version=2, entities={CameraStore.Camera.class, CameraStore.Preset.class,
    CameraStore.Asset.class, CameraStore.Task.class, CameraStore.Event.class,
    CameraStore.Part.class})
public abstract class CameraStore extends RoomDatabase {
    private static CameraStore instance;
    static final String NAME="znsh-camera.db";

    // Scope is a hash of the library plus the logical file name. A camera in
    // two libraries has independent queues, receipt history and download rules.
    public static class Item {
        @NonNull public String scope="";
        public int position;
        @NonNull public String payload="";
    }
    @Entity(tableName="camera", primaryKeys={"scope","position"})
    public static class Camera extends Item { @NonNull public String id=""; }
    @Entity(tableName="preset", primaryKeys={"scope","position"})
    public static class Preset extends Item { @NonNull public String name=""; }
    @Entity(tableName="asset", primaryKeys={"scope","position"})
    public static class Asset extends Item { public long remoteHandle; public long bytes; }
    @Entity(tableName="transfer_task", primaryKeys={"scope","position"},
        indices=@Index(value={"scope","state"},name="task_state"))
    public static class Task {
        @NonNull public String scope="";
        public int position;
        @NonNull public String state="";
    }
    @Entity(tableName="event_log", primaryKeys={"scope","position"})
    public static class Event extends Item {}
    @Entity(tableName="checkpoint", primaryKeys={"scope","position"})
    public static class Part extends Item {}

    @Dao public interface Records {
        @Insert void camera(Camera row);
        @Insert void preset(Preset row);
        @Insert void asset(Asset row);
        @Insert void task(Task row);
        @Insert void event(Event row);
        @Insert void part(Part row);
        @Query("SELECT * FROM camera WHERE scope=:s ORDER BY position") List<Camera> cameras(String s);
        @Query("SELECT * FROM preset WHERE scope=:s ORDER BY position") List<Preset> presets(String s);
        @Query("SELECT * FROM checkpoint WHERE scope=:s ORDER BY position") List<Part> parts(String s);
        @Query("SELECT * FROM event_log WHERE scope=:s ORDER BY position") List<Event> events(String s);
        @Query("SELECT * FROM asset WHERE scope=:s ORDER BY position") List<Asset> assets(String s);
        @Query("SELECT * FROM transfer_task WHERE scope=:s ORDER BY position") List<Task> tasks(String s);
        @Query("DELETE FROM camera WHERE scope=:s") void removeCameras(String s);
        @Query("DELETE FROM preset WHERE scope=:s") void removePresets(String s);
        @Query("DELETE FROM checkpoint WHERE scope=:s") void removeParts(String s);
        @Query("DELETE FROM event_log WHERE scope=:s") void removeEvents(String s);
        @Query("DELETE FROM asset WHERE scope=:s") void removeAssets(String s);
        @Query("DELETE FROM transfer_task WHERE scope=:s") void removeTasks(String s);
    }
    public abstract Records records();

    // Version 1 has the same record layout. Both directions preserve all rows.
    public static final Migration UPGRADE=new Migration(1,2) {
        @Override public void migrate(@NonNull SupportSQLiteDatabase db) {
            db.execSQL("CREATE INDEX IF NOT EXISTS task_state ON transfer_task(scope,state)");
        }
    };
    public static final Migration DOWNGRADE=new Migration(2,1) {
        @Override public void migrate(@NonNull SupportSQLiteDatabase db) {
            db.execSQL("DROP INDEX IF EXISTS task_state");
        }
    };
    private static synchronized CameraStore open(Context context) {
        if(instance==null) {
            instance=Room.databaseBuilder(context.getApplicationContext(),CameraStore.class,NAME)
                .addMigrations(UPGRADE,DOWNGRADE).build();
        }
        return instance;
    }

    private static void remove(Records r,String scope) {
        r.removeCameras(scope);
        r.removePresets(scope);
        r.removeTasks(scope);
        r.removeAssets(scope);
        r.removeEvents(scope);
        r.removeParts(scope);
    }

    private static void save(Records r,String scope,boolean registry,JSONObject data) throws JSONException {
        remove(r,scope);
        if(registry) {
            JSONObject cameras=data.getJSONObject("cameras");
            int index=0;
            for(Iterator<String> it=cameras.keys();it.hasNext();) {
                Camera row=new Camera();
                row.scope=scope;
                row.position=index++;
                row.id=it.next();
                row.payload=cameras.getJSONObject(row.id).toString();
                r.camera(row);
            }
            JSONObject presets=data.getJSONObject("presets");
            index=0;
            for(Iterator<String> it=presets.keys();it.hasNext();) {
                Preset row=new Preset();
                row.scope=scope;
                row.position=index++;
                row.name=it.next();
                row.payload=presets.getJSONObject(row.name).toString();
                r.preset(row);
            }
            data.remove("cameras");
            data.remove("presets");
        } else {
            int ordinal=0;
            for(String state:new String[]{"pending","failed"}) {
                JSONArray files=data.getJSONArray(state);
                for(int i=0;i<files.length();i++) {
                    JSONObject file=files.getJSONObject(i);
                    Asset asset=new Asset();
                    asset.scope=scope;
                    asset.position=ordinal;
                    asset.payload=file.toString();
                    asset.remoteHandle=file.getLong("handle");
                    asset.bytes=file.getLong("bytes");
                    r.asset(asset);
                    Task task=new Task();
                    task.scope=scope;
                    task.position=ordinal++;
                    task.state=state;
                    r.task(task);
                }
                data.remove(state);
            }
            JSONArray events=data.getJSONArray("history");
            for(int i=0;i<events.length();i++) {
                Event event=new Event();
                event.scope=scope;
                event.position=i;
                event.payload=events.getJSONObject(i).toString();
                r.event(event);
            }
            data.remove("history");
        }
        // A 32k-entry receipt set is larger than Android's cursor window.
        String json=data.toString();
        int index=0;
        for(int start=0;start<json.length();) {
            int end=Math.min(json.length(),start+65536);
            if(Character.isHighSurrogate(json.charAt(end-1))) end--;
            Part part=new Part();
            part.scope=scope;
            part.position=index++;
            part.payload=json.substring(start,end);
            r.part(part);
            start=end;
        }
    }

    private static JSONObject read(Records r,String scope,boolean registry) throws JSONException {
        StringBuilder metadata=new StringBuilder();
        int index=0;
        for(Part part:r.parts(scope)) {
            if(part.position!=index++) throw new JSONException("Incomplete checkpoint");
            metadata.append(part.payload);
        }
        if(index==0) return null;
        JSONObject data=new JSONObject(metadata.toString());
        if(registry) {
            JSONObject cameras=new JSONObject(), presets=new JSONObject();
            for(Camera c:r.cameras(scope)) cameras.put(c.id,new JSONObject(c.payload));
            for(Preset p:r.presets(scope)) presets.put(p.name,new JSONObject(p.payload));
            data.put("cameras",cameras).put("presets",presets);
        } else {
            JSONArray pending=new JSONArray(), failed=new JSONArray(), history=new JSONArray();
            List<Task> tasks=r.tasks(scope);
            List<Asset> files=r.assets(scope);
            if(files.size()!=tasks.size()) throw new JSONException("Incomplete queue");
            for(int i=0;i<tasks.size();i++) {
                Task task=tasks.get(i);
                Asset asset=files.get(i);
                if(task.position!=i || asset.position!=i) throw new JSONException("Unordered queue");
                if(!task.state.equals("pending")&&!task.state.equals("failed")) throw new JSONException("Unknown state");
                (task.state.equals("pending")?pending:failed).put(new JSONObject(asset.payload));
            }
            for(Event e:r.events(scope)) history.put(new JSONObject(e.payload));
            data.put("pending",pending).put("failed",failed).put("history",history);
        }
        return data;
    }

    static String command(Context context,JSONObject request) {
        try {
            String scope=request.getString("scope");
            if(!scope.matches("[0-9a-f]{64}")) throw new JSONException("Invalid scope");
            boolean registry=request.getBoolean("registry");
            CameraStore db=open(context);
            return db.runInTransaction((java.util.concurrent.Callable<String>)()->{
                Records r=db.records();
                switch(request.getString("action")) {
                    case "read":
                        return new JSONObject().put("data",read(r,scope,registry)).toString();
                    case "write":
                        save(r,scope,registry,request.getJSONObject("data"));
                        if(request.has("forget")) {
                            String queue=request.getString("forget");
                            if(!registry||!queue.matches("[0-9a-f]{64}")||queue.equals(scope))
                                throw new JSONException("Invalid queue");
                            remove(r,queue);
                        }
                        return "{}";
                    default: throw new JSONException("Unknown database command");
                }
            });
        } catch(Exception | LinkageError failure) {
            return "{\"error\":\"Camera database unavailable. Check free space and retry.\"}";
        }
    }
}
