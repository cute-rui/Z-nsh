package org.znsh.radio;

import android.app.Activity;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.graphics.ImageFormat;
import android.hardware.camera2.*;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.nfc.*;
import android.nfc.tech.Ndef;
import android.os.*;
import android.util.Size;
import android.view.*;
import android.widget.*;
import java.nio.ByteBuffer;
import java.util.Arrays;

/** Foreground only. A session can supply one result to its original caller. */
public final class CodeReader extends Activity implements SurfaceHolder.Callback {
    private static final String MIME="application/vnd.znsh.camera+json";
    private static final String ERROR="{\"error\":true}";
    private static final String WAIT="{\"waiting\":true}";
    private static String client="", result="";
    private static long deadline, serial;
    private static final Handler MAIN=new Handler(Looper.getMainLooper());

    static synchronized String request(Context ctx,String action) {
        if (SystemClock.elapsedRealtime()>=deadline) { result=""; client=""; }
        if (action.startsWith("take-")) {
            if (!action.substring(5).equals(client)) return ERROR;
            if (result.isEmpty()) return WAIT;
            String value=result;
            result=""; client="";
            return value;
        }
        if (!client.isEmpty() || !(action.equals("camera") || action.equals("nfc") || action.equals("recovery"))) return ERROR;
        long id=++serial;
        client=action.equals("recovery")?"recovery":"camera";
        deadline=SystemClock.elapsedRealtime()+90000;
        MAIN.postDelayed(()->expire(id),90000);
        try {
            ctx.startActivity(new Intent(ctx,CodeReader.class).putExtra("mode",action)
                .putExtra("serial",id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            return WAIT;
        } catch (RuntimeException e) { client=""; return ERROR; }
    }
    private static synchronized void expire(long id) {
        if (id==serial) { client=""; result=""; }
    }
    private static synchronized void complete(long id,String value){
        if (serial==id && !client.isEmpty() && result.isEmpty()) result=value;
    }

    private long id;
    private String mode;
    private NfcAdapter adapter;
    private HandlerThread worker;
    private Handler camera;
    private CameraDevice device;
    private ImageReader images;
    private SurfaceHolder surface;
    private boolean resumed, opening, permissionPending;
    private volatile boolean stopped;
    private TextView message;
    private long lastFrame;

    @Override protected void onCreate(Bundle state) {
        super.onCreate(state);
        id=getIntent().getLongExtra("serial",0);
        mode=getIntent().getStringExtra("mode");
        if (id==0 || mode==null || state!=null) {finish();return;}
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE | WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        LinearLayout page=new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setGravity(Gravity.CENTER);
        page.setPadding(24,80,24,80);
        message=new TextView(this);
        message.setTextSize(18);
        message.setGravity(Gravity.CENTER);
        message.setPadding(12,24,12,24);
        message.setText(mode.equals("nfc")?AppText.text("Hold a Z-nsh camera tag near the phone", "请将 Z-nsh 相机标签靠近手机", "Z-nsh カメラタグをスマートフォンに近づけてください"):
            mode.equals("recovery")?AppText.text("Scan your recovery key", "扫描恢复密钥", "復旧キーをスキャン"):AppText.text("Scan a Z-nsh camera code", "扫描 Z-nsh 相机二维码", "Z-nsh カメラコードをスキャン"));
        page.addView(message);
        if (mode.equals("nfc")) {
            adapter=NfcAdapter.getDefaultAdapter(this);
        } else {
            worker=new HandlerThread("Camera code");
            worker.start();
            camera=new Handler(worker.getLooper());
            SurfaceView preview=new SurfaceView(this);
            preview.getHolder().addCallback(this);
            page.addView(preview,new LinearLayout.LayoutParams(-1,0,1f));
        }
        Button cancel=new Button(this);
        cancel.setText(android.R.string.cancel);
        cancel.setOnClickListener(v->finish());
        page.addView(cancel);
        setContentView(page);
        MAIN.postDelayed(()->{if(!stopped)finish();},75000);
    }
    private void fail(String text) {
        runOnUiThread(()->{
            if(stopped)return;
            message.setText(text);
            MAIN.postDelayed(()->{if(!stopped)finish();},3000);
        });
    }
    private void accept(String value) {
        if (value==null) return;
        runOnUiThread(()->{
            if(!stopped && resumed){ complete(id,value);finish(); }
        });
    }
    private void tag(Tag tag){
        try {
            Ndef ndef=Ndef.get(tag);
            NdefMessage data=ndef==null?null:ndef.getCachedNdefMessage();
            if (data!=null && data.getRecords().length==1) {
                NdefRecord record=data.getRecords()[0];
                if (record.getTnf()==NdefRecord.TNF_MIME_MEDIA && MIME.equals(record.toMimeType()) && record.getPayload().length<=512) {
                    String parsed=CameraRadio.readSymbol(0,0,record.getPayload(),false);
                    if (parsed!=null) {accept(parsed);return;}
                }
            }
        } catch (RuntimeException ignored) {}
        fail(AppText.text("Unsupported tag. Use a Z-nsh camera tag.", "不支持此标签，请使用 Z-nsh 相机标签。", "このタグは使えません。Z-nsh カメラタグを使用してください。"));
    }
    @Override protected void onResume(){
        super.onResume();
        resumed=true;
        if(mode==null || isFinishing())return;
        if(mode.equals("nfc")){
            try {
                if(adapter==null || !adapter.isEnabled()){ fail(AppText.text("Enable NFC to read a tag.", "请开启 NFC 以读取标签。", "タグを読むには NFC をオンにしてください。"));return; }
                adapter.enableReaderMode(this,this::tag,NfcAdapter.FLAG_READER_NFC_A|NfcAdapter.FLAG_READER_NFC_B|
                    NfcAdapter.FLAG_READER_NFC_F|NfcAdapter.FLAG_READER_NFC_V,null);
            } catch (RuntimeException e){ fail(AppText.text("NFC unavailable", "NFC 不可用", "NFC を使用できません")); }
        } else if (checkSelfPermission("android.permission.CAMERA")!=PackageManager.PERMISSION_GRANTED){
            if(!permissionPending){
                permissionPending=true;
                requestPermissions(new String[]{"android.permission.CAMERA"},71);
            }
        } else start();
    }
    @Override public void onRequestPermissionsResult(int code,String[] permissions,int[] grants){
        super.onRequestPermissionsResult(code,permissions,grants);
        permissionPending=false;
        if(grants.length==0 || grants[0]!=PackageManager.PERMISSION_GRANTED) finish();
        else start();
    }
    @Override public void surfaceCreated(SurfaceHolder holder){surface=holder;start();}
    @Override public void surfaceChanged(SurfaceHolder holder,int format,int w,int h){}
    @Override public void surfaceDestroyed(SurfaceHolder holder){surface=null;if(opening)finish();}
    private void start(){
        if(!resumed || opening || surface==null || stopped ||
           checkSelfPermission("android.permission.CAMERA")!=PackageManager.PERMISSION_GRANTED)return;
        opening=true;
        CameraManager manager=getSystemService(CameraManager.class);
        try {
            for(String key:manager.getCameraIdList()){
                CameraCharacteristics c=manager.getCameraCharacteristics(key);
                if(!Integer.valueOf(CameraCharacteristics.LENS_FACING_BACK).equals(c.get(CameraCharacteristics.LENS_FACING)))continue;
                StreamConfigurationMap map=c.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
                if(map==null)continue;
                Size best=null;
                Size[] sizes=map.getOutputSizes(ImageFormat.YUV_420_888);
                Size[] previews=map.getOutputSizes(SurfaceHolder.class);
                if(sizes==null || previews==null)continue;
                for(Size size:sizes){
                    if(size.getWidth()>1280 || size.getHeight()>960 || !Arrays.asList(previews).contains(size))continue;
                    if(best==null || size.getWidth()*size.getHeight()>best.getWidth()*best.getHeight())best=size;
                }
                if(best==null)continue;
                surface.setFixedSize(best.getWidth(),best.getHeight());
                final Surface preview=surface.getSurface();
                final Size size=best;
                manager.openCamera(key,new CameraDevice.StateCallback(){
                    @Override public void onOpened(CameraDevice d){
                        if(stopped){d.close();return;}
                        device=d;
                        try{
                            images=ImageReader.newInstance(size.getWidth(),size.getHeight(),ImageFormat.YUV_420_888,2);
                            images.setOnImageAvailableListener(CodeReader.this::frame,camera);
                            Surface reader=images.getSurface();
                            CaptureRequest.Builder request=d.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
                            request.addTarget(preview);request.addTarget(reader);
                            d.createCaptureSession(Arrays.asList(preview,reader),new CameraCaptureSession.StateCallback(){
                                @Override public void onConfigured(CameraCaptureSession session){
                                    if(stopped){session.close();return;}
                                    try { session.setRepeatingRequest(request.build(),null,camera); }
                                    catch(Exception e){ fail(AppText.text("Camera preview unavailable", "无法预览相机画面", "カメラのプレビューを表示できません")); }
                                }
                                @Override public void onConfigureFailed(CameraCaptureSession session){fail(AppText.text("Camera preview unavailable", "无法预览相机画面", "カメラのプレビューを表示できません"));}
                            },camera);
                        }catch(Exception e){fail(AppText.text("Camera unavailable", "无法使用相机", "カメラを使用できません"));}
                    }
                    @Override public void onDisconnected(CameraDevice d){d.close();fail(AppText.text("Camera disconnected", "相机已断开", "カメラとの接続が切れました"));}
                    @Override public void onError(CameraDevice d,int code){d.close();fail(AppText.text("Camera unavailable", "无法使用相机", "カメラを使用できません"));}
                },camera);
                return;
            }
        } catch(Exception ignored){}
        fail(AppText.text("Rear camera unavailable", "后置相机不可用", "背面カメラを使用できません"));
    }
    private void frame(ImageReader reader){
        try(Image image=reader.acquireLatestImage()){
            long now=SystemClock.elapsedRealtime();
            if(stopped || image==null || now-lastFrame<250)return;
            lastFrame=now;
            int w=image.getWidth(),h=image.getHeight();
            Image.Plane plane=image.getPlanes()[0];
            if(plane.getPixelStride()!=1)return;
            byte[] data=new byte[w*h];
            ByteBuffer buf=plane.getBuffer();
            int start=buf.position();
            for(int y=0;y<h;y++){
                buf.position(start+y*plane.getRowStride());
                buf.get(data,y*w,w);
            }
            accept(CameraRadio.readSymbol(w,h,data,mode.equals("recovery")));
        } catch(RuntimeException e){fail(AppText.text("Camera preview unavailable", "无法预览相机画面", "カメラのプレビューを表示できません"));}
    }
    @Override protected void onPause(){
        resumed=false;
        if(adapter!=null)try {adapter.disableReaderMode(this);}catch(RuntimeException ignored){}
        super.onPause();
        if(!permissionPending && !isFinishing())finish();
    }
    @Override protected void onDestroy(){
        stopped=true;
        complete(id,"{\"cancelled\":true}");
        if(camera!=null)camera.post(()->{
            if(device!=null)device.close();
            if(images!=null)images.close();
            worker.quitSafely();
        });
        super.onDestroy();
    }
}
