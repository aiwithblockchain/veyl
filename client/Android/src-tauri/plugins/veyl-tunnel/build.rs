const COMMANDS: &[&str] = &["ping"];

fn main() {
    tauri_plugin::Builder::new(COMMANDS)
        .android_path("android")
        .build();

    if let Err(error) = inject_android_manifest() {
        // 注入失败会让 VpnService / 权限缺失，必须在构建期失败而不是静默继续。
        panic!("veyl-tunnel: 注入 AndroidManifest 失败：{error}");
    }
}

fn inject_android_manifest() -> Result<(), Box<dyn std::error::Error>> {
    tauri_plugin::mobile::update_android_manifest(
        "veyl-tunnel-permissions",
        "manifest",
        r#"<uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />
<uses-permission android:name="android.permission.FOREGROUND_SERVICE" />
<uses-permission android:name="android.permission.FOREGROUND_SERVICE_SPECIAL_USE" />
<uses-permission android:name="android.permission.POST_NOTIFICATIONS" />"#
            .to_string(),
    )?;

    tauri_plugin::mobile::update_android_manifest(
        "veyl-tunnel-service",
        "application",
        r#"<service
    android:name="xyz.dessage.veyl.tunnel.VeylVpnService"
    android:process=":tunnel"
    android:exported="false"
    android:foregroundServiceType="specialUse"
    android:permission="android.permission.BIND_VPN_SERVICE">
    <intent-filter>
        <action android:name="android.net.VpnService" />
    </intent-filter>
    <meta-data
        android:name="android.net.VpnService.SUPPORTS_ALWAYS_ON"
        android:value="true" />
    <property
        android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE"
        android:value="vpn" />
</service>"#
            .to_string(),
    )?;

    tauri_plugin::mobile::update_android_manifest(
        "veyl-tunnel-control-service",
        "application",
        r#"<service
    android:name="xyz.dessage.veyl.tunnel.TunnelControlService"
    android:process=":tunnel"
    android:exported="false" />"#
            .to_string(),
    )?;

    Ok(())
}
