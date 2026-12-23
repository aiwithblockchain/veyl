package xyz.dessage.veyl.tunnel;

oneway interface ITunnelCallback {
    void onStatus(String statusJson);
    void onSpeedSnapshot(String snapshotJson);
}
