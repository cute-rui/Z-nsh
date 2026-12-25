package org.znsh.radio;

import java.nio.ByteBuffer;
import java.util.Arrays;

public final class Nv21Test {
    public static void main(String[] args) {
        for (int step : new int[] {1, 2}) {
            byte[] frame = new byte[12];
            ByteBuffer y = ByteBuffer.wrap(new byte[] {0,1,2,3,4,0,0,5,6,7,8});
            y.position(1);
            Nv21.plane(y,6,1,4,2,frame,0,1);
            byte[] uv = {10,9,12,11};
            ByteBuffer u = ByteBuffer.wrap(step == 2 ? uv : new byte[] {10,12});
            ByteBuffer v = ByteBuffer.wrap(step == 2 ? uv : new byte[] {9,11});
            if (step == 2) v.position(1);
            Nv21.plane(v,4,step,2,1,frame,8,2);
            Nv21.plane(u,4,step,2,1,frame,9,2);
            if (!Arrays.equals(frame,new byte[] {1,2,3,4,5,6,7,8,9,10,11,12}))
                throw new AssertionError(Arrays.toString(frame));
        }
    }
}
