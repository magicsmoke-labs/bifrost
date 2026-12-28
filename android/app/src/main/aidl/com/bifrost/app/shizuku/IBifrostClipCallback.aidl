package com.bifrost.app.shizuku;

oneway interface IBifrostClipCallback {
    void onClipText(String text);
    void onClipImageBytes(String mimeType, in byte[] data);
    void onClipUri(String mimeType, String uriString);
    void onStatus(String status);
}
