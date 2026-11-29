#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#include <stdbool.h>
#include <stdint.h>

extern void aipp_open_notification_conversation(int64_t id);
extern void aipp_click_approval_button(int64_t id, const char *key);
extern bool aipp_approval_ticket_live(const char *id);

// Accessed on the main queue. Each live request has its own category so simultaneous
// offers (including different command-prefix labels) cannot replace each other's actions.
static NSMutableDictionary<NSString *, UNNotificationCategory *> *approvalCategories;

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
    } else if ([response.actionIdentifier hasPrefix:@"aipp-approval:"]) {
        NSString *key = [response.actionIdentifier substringFromIndex:@"aipp-approval:".length];
        aipp_click_approval_button(source.longLongValue, key.UTF8String);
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

void aipp_forget_approval_category(const char *ticket) {
    NSString *identifier = [@"aipp-approval:" stringByAppendingString:[NSString stringWithUTF8String:ticket]];
    dispatch_async(dispatch_get_main_queue(), ^{
        if (!approvalCategories[identifier]) return;
        [approvalCategories removeObjectForKey:identifier];
        UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
        [center setNotificationCategories:[NSSet setWithArray:approvalCategories.allValues]];
        [center removeDeliveredNotificationsWithIdentifiers:@[identifier]];
    });
}

void aipp_send_conversation_notification(int64_t source, const char *title, const char *body, bool sound, const char *buttons) {
    @autoreleasepool {
        UNMutableNotificationContent *content = [UNMutableNotificationContent new];
        content.title = [NSString stringWithUTF8String:title];
        content.body = [NSString stringWithUTF8String:body];
        content.userInfo = @{@"conversation": @(source)};
        if (sound) content.sound = [UNNotificationSound soundNamed:@"Ping.aiff"];
        NSData *data = [[NSString stringWithUTF8String:buttons] dataUsingEncoding:NSUTF8StringEncoding];
        NSArray<NSDictionary *> *choices = [NSJSONSerialization JSONObjectWithData:data options:0 error:NULL];
        NSString *ticket = [choices.firstObject[@"key"] componentsSeparatedByString:@":"].firstObject;
        dispatch_async(dispatch_get_main_queue(), ^{
            NSString *identifier = NSUUID.UUID.UUIDString;
            if (choices.count) {
                if (!aipp_approval_ticket_live(ticket.UTF8String)) return;
                identifier = [@"aipp-approval:" stringByAppendingString:ticket];
                NSMutableArray *actions = [NSMutableArray array];
                for (NSDictionary *choice in choices) {
                    [actions addObject:[UNNotificationAction actionWithIdentifier:[@"aipp-approval:" stringByAppendingString:choice[@"key"]]
                        title:choice[@"label"] options:UNNotificationActionOptionAuthenticationRequired]];
                }
                content.categoryIdentifier = identifier;
                if (!approvalCategories) approvalCategories = [NSMutableDictionary dictionary];
                approvalCategories[identifier] = [UNNotificationCategory categoryWithIdentifier:identifier actions:actions
                    intentIdentifiers:@[] options:UNNotificationCategoryOptionNone];
                [UNUserNotificationCenter.currentNotificationCenter setNotificationCategories:[NSSet setWithArray:approvalCategories.allValues]];
            }
            UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:identifier content:content trigger:nil];
            UNUserNotificationCenter *center = UNUserNotificationCenter.currentNotificationCenter;
            [center requestAuthorizationWithOptions:UNAuthorizationOptionAlert | UNAuthorizationOptionSound
                                  completionHandler:^(BOOL granted, NSError *error) {
                if (error) NSLog(@"Conversation notification authorization failed: %@", error.localizedDescription);
                if (!granted || (ticket && !aipp_approval_ticket_live(ticket.UTF8String))) return;
                [center addNotificationRequest:request withCompletionHandler:^(NSError *deliveryError) {
                    if (deliveryError) NSLog(@"Conversation notification failed: %@", deliveryError.localizedDescription);
                }];
            }];
        });
    }
}
