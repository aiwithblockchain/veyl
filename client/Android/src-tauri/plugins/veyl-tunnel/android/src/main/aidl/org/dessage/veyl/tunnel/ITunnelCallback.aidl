package org.dessage.veyl.tunnel;

oneway interface ITunnelCallback {
    void onStatus(String statusJson);
    void onSpeedSnapshot(String snapshotJson);
}
