package xyz.dessage.veyl.tunnel;

import xyz.dessage.veyl.tunnel.ITunnelCallback;

interface ITunnelControl {
    String subscribe(ITunnelCallback callback);
    void unsubscribe(ITunnelCallback callback);

    String tunnelStatus();

    String beginPermission(String attemptToken, String profileId);
    String permissionGranted(String attemptToken);
    String permissionAborted(String attemptToken, String reason);

    String tunnelStart(String token, String profileId);
    String tunnelStop();

    String selectOutbound(String group, String outbound);
    String speedTest(String tagsJson);
}
