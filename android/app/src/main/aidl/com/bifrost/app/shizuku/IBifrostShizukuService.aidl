package com.bifrost.app.shizuku;

import com.bifrost.app.shizuku.IBifrostClipCallback;

interface IBifrostShizukuService {
    void destroy() = 16777114;

    int getUid() = 1;
    boolean startClipboardListener(IBifrostClipCallback callback) = 2;
    void stopClipboardListener() = 3;
    boolean execShellCommand(String command) = 4;
    byte[] captureScreenPng() = 5;
}
