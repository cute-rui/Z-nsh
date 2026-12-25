package org.znsh.radio;

import java.io.*;
import java.nio.file.*;
import java.nio.file.attribute.BasicFileAttributes;
import java.security.*;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;

/** Portable copy plan. Never include account state, sidecars, previews or trash. */
final class Originals {
    private static final Set<String> MEDIA = new HashSet<>(Arrays.asList(
        "jpg","jpeg","mpo","nef","nrw","nefx","dng","arw","cr2","cr3","raf","orf","rw2",
        "heic","heif","png","webp","bmp","tif","tiff","mp4","mov","m4v","avi","mkv","wav"));
    private static final Set<String> PRIVATE = new HashSet<>(Arrays.asList(
        "settings","albums","presets","color-profiles","signed-updates"));

    static final class Entry {
        final Path path;
        final long bytes, modified;
        Entry(Path path,BasicFileAttributes attrs) {
            this.path=path; bytes=attrs.size(); modified=attrs.lastModifiedTime().toMillis();
        }
    }
    final List<Entry> items=new ArrayList<>();
    final Path root;
    long total;

    Originals(Path library,AtomicBoolean stop) throws IOException {
        root=library.toRealPath();
        if (!Files.isRegularFile(root.resolve(".znsh/library.db"),LinkOption.NOFOLLOW_LINKS))
            throw new IOException("Open an indexed library");
        Files.walkFileTree(root,new SimpleFileVisitor<Path>(){
            @Override public FileVisitResult preVisitDirectory(Path dir,BasicFileAttributes attributes)throws IOException{
                if(stop.get())throw new InterruptedIOException();
                if(root.equals(dir))return FileVisitResult.CONTINUE;
                String name=dir.getFileName().toString();
                if(name.startsWith(".")||PRIVATE.contains(name.toLowerCase(Locale.ROOT)))return FileVisitResult.SKIP_SUBTREE;
                if(root.relativize(dir).getNameCount()>64)throw new IOException("Directory is too deep");
                return FileVisitResult.CONTINUE;
            }
            @Override public FileVisitResult visitFile(Path path,BasicFileAttributes attrs)throws IOException{
                if(stop.get())throw new InterruptedIOException();
                String name=path.getFileName().toString();
                int dot=name.lastIndexOf('.');
                if(attrs.isRegularFile()&&!name.startsWith(".")&&dot>0&&MEDIA.contains(name.substring(dot+1).toLowerCase(Locale.ROOT))){
                    if(items.size()>=100000)throw new IOException("Too many items");
                    items.add(new Entry(root.relativize(path),attrs));
                    total=Math.addExact(total,attrs.size());
                }
                return FileVisitResult.CONTINUE;
            }
        });
    }

    private Path checked(Entry entry)throws IOException{
        Path file=root.resolve(entry.path);
        BasicFileAttributes attrs=Files.readAttributes(file,BasicFileAttributes.class,LinkOption.NOFOLLOW_LINKS);
        if(!attrs.isRegularFile()||attrs.size()!=entry.bytes||attrs.lastModifiedTime().toMillis()!=entry.modified||
            !file.toRealPath().equals(file)||!file.startsWith(root))throw new IOException("Original changed");
        return file;
    }
    private static byte[] transfer(InputStream in,OutputStream out,long expected,AtomicBoolean stop)throws Exception{
        MessageDigest hash=MessageDigest.getInstance("SHA-256");
        byte[] buffer=new byte[131072];
        long size=0;
        while(true){
            if(stop.get())throw new InterruptedIOException();
            int n=in.read(buffer);
            if(n<0)break;
            if(n==0 || (size+=n)>expected)throw new IOException("Unexpected length");
            hash.update(buffer,0,n);
            if(out!=null)out.write(buffer,0,n);
        }
        if(size!=expected)throw new IOException("Incomplete file");
        return hash.digest();
    }
    byte[] copy(Entry entry,OutputStream out,AtomicBoolean stop)throws Exception{
        if(out==null)throw new IOException("No output stream");
        try(InputStream in=Files.newInputStream(checked(entry),LinkOption.NOFOLLOW_LINKS)){
            byte[] digest=transfer(in,out,entry.bytes,stop);
            checked(entry);
            out.flush();
            return digest;
        }
    }
    static void verify(Entry entry,InputStream in,byte[] expected,AtomicBoolean stop)throws Exception{
        if(in==null || !MessageDigest.isEqual(transfer(in,null,entry.bytes,stop),expected))
            throw new IOException("Verification failed");
    }
}
