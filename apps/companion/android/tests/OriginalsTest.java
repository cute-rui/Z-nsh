package org.znsh.radio;

import java.io.*;
import java.nio.file.*;
import java.util.Arrays;
import java.util.concurrent.atomic.AtomicBoolean;

public final class OriginalsTest {
    public static void main(String[] args)throws Exception{
        Path root=Files.createTempDirectory("private-library");
        for(String file:new String[]{".znsh/library.db",".znsh/thumb.jpg",".znsh-camera/user.jpg",
            "settings/account.json","presets/preset.png","albums/cover.png","Trip/Port.nxs",
            "Trip/Port.NEF","Trip/Port.jpg","Trip/clip.MOV","Trip/Port.wav"}){
            Path path=root.resolve(file);
            Files.createDirectories(path.getParent());
            Files.write(path,new byte[]{3,4,5,6});
        }
        Files.createSymbolicLink(root.resolve("Link.jpg"),root.resolve("Trip/Port.jpg"));
        AtomicBoolean stop=new AtomicBoolean();
        Originals plan=new Originals(root,stop);
        if(plan.total!=16||plan.items.size()!=4)throw new AssertionError("Media filter");
        for(Originals.Entry item:plan.items){
            if(!item.path.startsWith("Trip")||item.path.toString().endsWith(".nxs"))throw new AssertionError(item.path);
            ByteArrayOutputStream dest=new ByteArrayOutputStream();
            byte[] digest=plan.copy(item,dest,stop);
            Originals.verify(item,new ByteArrayInputStream(dest.toByteArray()),digest,stop);
            for(byte[] data:Arrays.asList(new byte[]{3,4},new byte[]{3,4,5,7})){
                try{
                    Originals.verify(item,new ByteArrayInputStream(data),digest,stop);
                    throw new AssertionError("Corrupt copy accepted");
                }catch(IOException expected){}
            }
        }
        Originals.Entry first=plan.items.get(0);
        Files.write(root.resolve(first.path),new byte[]{7});
        try {plan.copy(first,new ByteArrayOutputStream(),stop);throw new AssertionError("Replaced source");}
        catch(IOException expected){}
        stop.set(true);
        try {new Originals(root,stop);throw new AssertionError("Cancellation");}
        catch(InterruptedIOException expected){}
    }
}
