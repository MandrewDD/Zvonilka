package org.zvonilka.app;

import com.google.firebase.messaging.FirebaseMessagingService;
import com.google.firebase.messaging.RemoteMessage;

public final class PushService extends FirebaseMessagingService {
    @Override public void onNewToken(String token) {
        Social.register(this,token);
    }
    @Override public void onMessageReceived(RemoteMessage msg) {
        String kind=msg.getData().get("sync");
        if("invites".equals(kind)||"chat".equals(kind)){
            Native.init(getApplicationContext());
            Social.wake(this,"chat".equals(kind));
        }
    }
}
