package org.znsh.radio;

/** A camera scan never asks for a GPS fix. Earlier Android releases gate
 * nearby device discovery itself behind the location permission group. */
final class AccessPlan {
    static String[] permissions(String purpose,int sdk) {
        if ("external".equals(purpose)) return new String[]{"CAMERA"};
        if ("notifications".equals(purpose))
            return sdk>=33 ? new String[]{"POST_NOTIFICATIONS"} : new String[0];
        if ("wifi".equals(purpose) && sdk>=33) return new String[]{"NEARBY_WIFI_DEVICES"};
        if ("ble".equals(purpose) && sdk>=31)
            return new String[]{"BLUETOOTH_SCAN","BLUETOOTH_CONNECT"};
        if ("location".equals(purpose)||"wifi".equals(purpose)||"ble".equals(purpose))
            return new String[]{"ACCESS_COARSE_LOCATION","ACCESS_FINE_LOCATION"};
        return new String[0];
    }
}
