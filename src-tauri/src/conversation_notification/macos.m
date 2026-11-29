#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#include <stdbool.h>
#include <stdint.h>

extern void aipp_open_notification_conversation(int64_t id);

@interface AippConversationNotifications : NSObject <UNUserNotificationCenterDelegate>
@end

@implementation AippConversationNotifications
- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions))completion {
    completion(UNNotificationPresentationOptionAlert | UNNotificationPresentationOptionSound);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
 didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completion {
    NSNumber *source = response.notification.request.content.userInfo[@"conversation"];
    if (source && [response.actionIdentifier isEqualToString:UNNotificationDefaultActionIdentifier]) {
        aipp_open_notification_conversation(source.longLongValue);
    }
    completion();
}
@end

bool aipp_install_notification_delegate(void) {
    if (!NSBundle.mainBundle.bundleIdentifier || !NSClassFromString(@"UNUserNotificationCenter")) return false;
    static AippConversationNotifications *delegate;
    delegate = [AippConversationNotifications new];
    UNUserNotificationCenter.currentNotificationCenter.delegate = delegate;
    return true;
}

void aipp_send_conversation_notification(int64_t source, const char *title, const char *body, bool sound) {
    @autoreleasepool {
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = [NSString stringWithUTF8String:title];
        content.body = [NSString stringWithUTF8String:body];
        content.userInfo = @{@"conversation": @(source)};
        if (sound) content.sound = [UNNotificationSound soundNamed:@"Ping.aiff"];
        UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:NSUUID.UUID.UUIDString
                                                                              content:content trigger:nil];
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                              completionHandler:^(BOOL granted, NSError *error) {
            if (error) NSLog(@"Conversation notification authorization failed: %@", error.localizedDescription);
            if (!granted) return;
            [center addNotificationRequest:request withCompletionHandler:^(NSError *deliveryError) {
                if (deliveryError) NSLog(@"Conversation notification failed: %@", deliveryError.localizedDescription);
            }];
        }];
    }
}
