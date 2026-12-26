package org.zvonilka.app;

import com.google.firebase.messaging.FirebaseMessagingService;
import com.google.firebase.messaging.RemoteMessage;

public final class PushService extends FirebaseMessagingService {
    @Override public void onNewToken(String token) {
        Social.register(this,token);
    }
    @Override public void onMessageReceived(RemoteMessage msg) {
        if("invites".equals(msg.getData().get("sync"))) Social.wake(this);
    }
}
