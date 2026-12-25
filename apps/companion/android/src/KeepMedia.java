package org.znsh.radio;

import android.app.Activity;
import android.content.*;
import android.net.Uri;
import android.os.*;
import android.provider.DocumentsContract;
import android.view.*;
import android.webkit.MimeTypeMap;
import android.widget.*;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;

/** Copy only after the user reviews the scope and grants a single tree. */
public final class KeepMedia extends Activity {
    private final AtomicBoolean stop=new AtomicBoolean();
    private Originals plan;
    private TextView details;
    private Button choose,cancel;
    private boolean working;
    private String text(String en,String zh,String ja){
        String language=getIntent().getStringExtra("language");
        return "中文".equals(language)?zh:"日本語".equals(language)?ja:en;
    }
    @Override protected void onCreate(Bundle saved){
        super.onCreate(saved);
        if(saved!=null || Build.VERSION.SDK_INT<26){finish();return;}
        LinearLayout view=new LinearLayout(this);
        view.setOrientation(LinearLayout.VERTICAL);
        view.setGravity(Gravity.CENTER);
        view.setPadding(42,88,42,88);
        details=new TextView(this);
        details.setTextSize(18);
        details.setText(text("Counting local media…","正在统计本地媒体…","ローカルメディアを集計中…"));
        view.addView(details);
        choose=new Button(this);
        choose.setAllCaps(false);
        choose.setText(text("Choose destination","选择目标文件夹","保存先を選択"));
        choose.setVisibility(View.GONE);
        choose.setOnClickListener(v->{
            choose.setEnabled(false);
            try{startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION|Intent.FLAG_GRANT_WRITE_URI_PERMISSION),1);}
            catch(Exception e){done(false,0);}
        });
        view.addView(choose);
        cancel=new Button(this);
        cancel.setText(android.R.string.cancel);
        cancel.setOnClickListener(v->{if(working){stop.set(true);cancel.setEnabled(false);}else finish();});
        view.addView(cancel);
        ScrollView scroll=new ScrollView(this);scroll.addView(view);setContentView(scroll);
        new Thread(()->{
            try{
                Originals files=new Originals(Paths.get(getIntent().getStringExtra("root")),stop);
                runOnUiThread(()->{
                    if(stop.get())return;
                    plan=files;
                    details.setText(files.items.size()+text(files.items.size()==1?" local file · ":" local files · "," 个本地文件 · "," ファイル · ")+
                        android.text.format.Formatter.formatFileSize(this,files.total)+"\n\n"+
                        text("Copy photos, videos and audio, including embedded GPS. Choose a trusted folder outside the library. Settings, credentials and edits stay behind.",
                        "复制照片、视频和音频，保留内嵌 GPS。请选择图库之外的可信文件夹。不会复制设置、凭据和编辑。",
                        "写真、動画、音声を埋め込み GPS ごとコピーします。ライブラリ外の信頼できるフォルダーを選んでください。設定、認証情報、編集は含みません。"));
                    if(!files.items.isEmpty())choose.setVisibility(View.VISIBLE);
                });
            }catch(Exception e){runOnUiThread(()->done(false,0));}
        },"Media review").start();
    }

    private static Uri create(ContentResolver resolver,Uri parent,String mime,String name)throws IOException{
        if(name.isEmpty()||name.equals(".")||name.equals("..")||name.indexOf('\\')>=0||name.indexOf('/')>=0)
            throw new IOException("Invalid name");
        Uri uri=DocumentsContract.createDocument(resolver,parent,mime,name);
        if(uri==null||!"content".equals(uri.getScheme())||!parent.getAuthority().equals(uri.getAuthority())||uri.equals(parent))
            throw new IOException("Provider failed to create a document");
        return uri;
    }
    @Override protected void onActivityResult(int request,int result,Intent data){
        super.onActivityResult(request,result,data);
        if(request!=1 || result!=RESULT_OK || data==null || data.getData()==null){finish();return;}
        Uri tree=data.getData();
        if(!DocumentsContract.isTreeUri(tree)||!"content".equals(tree.getScheme())||plan==null){done(false,0);return;}
        choose.setVisibility(View.GONE);working=true;
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        new Thread(()->export(tree),"Keep media").start();
    }

    private void export(Uri tree){
        int saved=0;
        ContentResolver resolver=getContentResolver();
        try{
            String directory=DocumentsContract.Document.MIME_TYPE_DIR;
            Uri parent=DocumentsContract.buildDocumentUriUsingTree(tree,DocumentsContract.getTreeDocumentId(tree));
            Uri dest=create(resolver,parent,directory,"Z-nsh "+System.currentTimeMillis());
            Map<Path,Uri> folders=new HashMap<>();
            for(Originals.Entry entry:plan.items){
                if(stop.get())break;
                Uri dir=dest;
                for(int i=1;i<entry.path.getNameCount();i++){
                    Path part=entry.path.subpath(0,i);
                    if(!folders.containsKey(part))folders.put(part,create(resolver,dir,directory,part.getFileName().toString()));
                    dir=folders.get(part);
                }
                String name=entry.path.getFileName().toString();
                String mime=MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substring(name.lastIndexOf('.')+1).toLowerCase(Locale.ROOT));
                Uri target=create(resolver,dir,mime==null?"application/octet-stream":mime,name);
                byte[] digest;
                try{
                    try(OutputStream out=resolver.openOutputStream(target,"w")){digest=plan.copy(entry,out,stop);}
                    try(InputStream in=resolver.openInputStream(target)){Originals.verify(entry,in,digest,stop);}
                }catch(Exception e){
                    try{DocumentsContract.deleteDocument(resolver,target);}catch(Exception ignored){}
                    throw e;
                }
                final int count=++saved;
                if(count==1||count%10==0)runOnUiThread(()->details.setText(count+" / "+plan.items.size()+"\n"+name));
            }
        }catch(Exception ignored){}
        final int count=saved;
        runOnUiThread(()->done(count==plan.items.size(),count));
    }
    private void done(boolean success,int saved){
        working=false;
        getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        choose.setVisibility(View.GONE);cancel.setText(android.R.string.ok);cancel.setEnabled(true);
        details.setText((success?text("Copies verified","已验证副本","コピーを検証しました"):
            text("Copy incomplete. Keep the original library.","复制未完成，请保留原图库。","コピーが未完了です。元のライブラリを残してください。"))+
            "\n"+saved+" / "+(plan==null?"—":plan.items.size()));
    }
    @Override protected void onDestroy(){stop.set(true);super.onDestroy();}
}
