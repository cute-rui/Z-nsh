package org.znsh.radio;
import java.util.Arrays;

public final class AccessPlanTest {
    public static void main(String[] args) {
        for (int sdk : new int[]{26,30,31,32,33,35}) {
            String[] gps={"ACCESS_COARSE_LOCATION","ACCESS_FINE_LOCATION"};
            expect(sdk,"location",gps);
            expect(sdk,"wifi",sdk<33?gps:new String[]{"NEARBY_WIFI_DEVICES"});
            expect(sdk,"ble",sdk<31?gps:new String[]{"BLUETOOTH_SCAN","BLUETOOTH_CONNECT"});
            expect(sdk,"notifications",sdk<33?new String[]{}:new String[]{"POST_NOTIFICATIONS"});
            expect(sdk,"external","CAMERA");
            expect(sdk,"unexpected");
            expect(sdk,null);
        }
    }
    static void expect(int sdk,String purpose,String... requested) {
        if(!Arrays.equals(requested,AccessPlan.permissions(purpose,sdk)))
            throw new AssertionError(sdk+" / "+purpose);
    }
}
