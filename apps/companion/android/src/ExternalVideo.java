package org.znsh.radio;

import android.Manifest;
import android.app.Activity;
import android.app.Application;
import android.content.Context;
import android.content.pm.PackageManager;
import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.graphics.YuvImage;
import android.hardware.camera2.*;
import android.hardware.camera2.params.StreamConfigurationMap;
import android.media.Image;
import android.media.ImageReader;
import android.os.*;
import android.util.Size;
import android.view.Surface;
import java.io.ByteArrayOutputStream;
import java.util.*;
import java.util.concurrent.atomic.AtomicReference;
import org.json.*;

/** Only system-advertised external devices are eligible. No built-in camera fallback. */
final class ExternalVideo extends CameraDevice.StateCallback implements Application.ActivityLifecycleCallbacks {
    private static ExternalVideo active;
    private final Application application;
    private final HandlerThread thread=new HandlerThread("znsh-uvc");
    private final Handler handler;
    private CameraDevice camera;
    private ImageReader reader;
    private volatile boolean closed;
    private volatile String error;
    private final AtomicReference<byte[]> latest=new AtomicReference<>();
    private byte[] yuv;

    private ExternalVideo(Application app){
        application=app;
        thread.start();
        handler=new Handler(thread.getLooper());
        app.registerActivityLifecycleCallbacks(this);
    }

    private static boolean external(CameraCharacteristics props){
        Integer facing=props.get(CameraCharacteristics.LENS_FACING);
        return facing!=null && facing==CameraCharacteristics.LENS_FACING_EXTERNAL;
    }
    static JSONObject devices(Context context)throws Exception{
        boolean allowed=context.checkSelfPermission(Manifest.permission.CAMERA)==PackageManager.PERMISSION_GRANTED;
        JSONArray devices=new JSONArray();
        if(allowed)try{
            CameraManager manager=context.getSystemService(CameraManager.class);
            for(String id:manager.getCameraIdList()){
                if(external(manager.getCameraCharacteristics(id)))devices.put(id);
            }
        } catch (CameraAccessException | RuntimeException unavailable) {
            // The system camera provider may be absent on USB host devices.
        }
        return new JSONObject().put("allowed",allowed).put("devices",devices)
            .put("usb",DirectVideo.list(context)).put("status",UsbHost.videoStatus());
    }
    static synchronized void start(Context context,String id,int edge)throws Exception{
        if(context.checkSelfPermission(Manifest.permission.CAMERA)!=PackageManager.PERMISSION_GRANTED)
            throw new SecurityException();
        CameraManager manager=context.getSystemService(CameraManager.class);
        CameraCharacteristics props=manager.getCameraCharacteristics(id);
        if(!external(props))throw new IllegalArgumentException();
        StreamConfigurationMap config=props.get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP);
        Size[] sizes=config==null?null:config.getOutputSizes(ImageFormat.YUV_420_888);
        Size choice=null;
        int area=0;
        if(sizes!=null)for(Size size:sizes){
            int w=size.getWidth(),h=size.getHeight();
            if(w>edge || h>1080 || w%2!=0 || h%2!=0 || w*h<=area)continue;
            choice=size;area=w*h;
        }
        if(choice==null)throw new IllegalArgumentException();
        stop();
        ExternalVideo next=new ExternalVideo((Application)context.getApplicationContext());
        active=next;
        try{
            next.reader=ImageReader.newInstance(choice.getWidth(),choice.getHeight(),ImageFormat.YUV_420_888,3);
            next.reader.setOnImageAvailableListener(next::copy,next.handler);
            manager.openCamera(id,next,next.handler);
        }catch(Exception e){stop();throw e;}
    }
    static synchronized void stop(){
        ExternalVideo old=active;
        active=null;
        if(old!=null)old.close();
    }
    static synchronized byte[] frame(){
        if(active==null||active.closed||active.error!=null)return new byte[0];
        return active.latest.getAndSet(null);
    }
    private void close(){
        if(closed)return;
        closed=true;
        application.unregisterActivityLifecycleCallbacks(this);
        handler.post(()->{
            if(camera!=null)camera.close();
            if(reader!=null)reader.close();
            latest.set(null);
            thread.quitSafely();
        });
    }
    private void failed(){
        error="External camera disconnected";
        close();
    }
    @Override public void onOpened(CameraDevice device){
        if(closed){device.close();return;}
        camera=device;
        try{
            Surface surface=reader.getSurface();
            CaptureRequest.Builder builder=device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW);
            builder.addTarget(surface);
            device.createCaptureSession(Collections.singletonList(surface),new CameraCaptureSession.StateCallback(){
                @Override public void onConfigured(CameraCaptureSession session){
                    if(closed){session.close();return;}
                    try{session.setRepeatingRequest(builder.build(),null,handler);}
                    catch(Exception failure){failed();}
                }
                @Override public void onConfigureFailed(CameraCaptureSession session){failed();}
            },handler);
        }catch(Exception failure){failed();}
    }
    @Override public void onDisconnected(CameraDevice device){device.close();failed();}
    @Override public void onError(CameraDevice device,int reason){device.close();failed();}
    private void copy(ImageReader source){
        if(closed)return;
        try(Image frame=source.acquireLatestImage()){
            if(frame==null||latest.get()!=null)return;
            int w=frame.getWidth(),h=frame.getHeight();
            if(yuv==null)yuv=new byte[w*h*3/2];
            Image.Plane[] planes=frame.getPlanes();
            for(int i=0;i<3;i++){
                Image.Plane p=planes[i];
                int step=i==0?1:2;
                Nv21.plane(p.getBuffer(),p.getRowStride(),p.getPixelStride(),w/step,h/step,yuv,
                        i==0?0:w*h+(i==1?1:0),step);
            }
            ByteArrayOutputStream output=new ByteArrayOutputStream();
            if(!new YuvImage(yuv,ImageFormat.NV21,w,h,null).compressToJpeg(new Rect(0,0,w,h),86,output)){
                failed();return;
            }
            latest.set(output.toByteArray());
        }catch(RuntimeException problem){failed();}
    }

    // Release capture even if the JavaScript worker is suspended while backgrounded.
    @Override public void onActivityPaused(Activity activity){close();}
    @Override public void onActivityCreated(Activity a,Bundle b){}
    @Override public void onActivityStarted(Activity a){}
    @Override public void onActivityResumed(Activity a){}
    @Override public void onActivityStopped(Activity a){}
    @Override public void onActivityDestroyed(Activity a){}
    @Override public void onActivitySaveInstanceState(Activity a,Bundle b){}
}
