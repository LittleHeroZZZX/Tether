#import <Foundation/Foundation.h>
#import <UserNotifications/UserNotifications.h>
#include <stdlib.h>
#include <string.h>

typedef void (*tether_un_click_cb_t)(const char *task_id, const char *session_id);

static tether_un_click_cb_t g_click_cb = NULL;

static BOOL tether_un_is_bundled_app(void) {
    @autoreleasepool {
        NSBundle *bundle = [NSBundle mainBundle];
        if (!bundle) return NO;
        NSString *bid = bundle.bundleIdentifier;
        if (!bid || bid.length == 0) return NO;
        NSString *path = bundle.bundlePath;
        return path != nil && [path hasSuffix:@".app"];
    }
}

static char *tether_un_strdup(NSString *str) {
    if (!str) return NULL;
    const char *utf8 = [str UTF8String];
    if (!utf8) return NULL;
    return strdup(utf8);
}

static NSString *tether_un_status_to_string(UNAuthorizationStatus status) {
    switch (status) {
        case UNAuthorizationStatusAuthorized:
            return @"authorized";
        case UNAuthorizationStatusProvisional:
            return @"provisional";
        case UNAuthorizationStatusDenied:
            return @"denied";
        case UNAuthorizationStatusNotDetermined:
            return @"not_determined";
        default:
            return @"not_determined";
    }
}

@interface TetherUNNotificationDelegate : NSObject <UNUserNotificationCenterDelegate>
+ (instancetype)sharedDelegate;
@end

@implementation TetherUNNotificationDelegate

+ (instancetype)sharedDelegate {
    static TetherUNNotificationDelegate *instance = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        instance = [[TetherUNNotificationDelegate alloc] init];
    });
    return instance;
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
       willPresentNotification:(UNNotification *)notification
         withCompletionHandler:(void (^)(UNNotificationPresentationOptions options))completionHandler {
    UNNotificationPresentationOptions opts = 0;
    if (@available(macOS 11.0, *)) {
        opts = UNNotificationPresentationOptionBanner | UNNotificationPresentationOptionList;
    } else {
        opts = UNNotificationPresentationOptionAlert;
    }
    if (notification.request.content.sound != nil) {
        opts |= UNNotificationPresentationOptionSound;
    }
    completionHandler(opts);
}

- (void)userNotificationCenter:(UNUserNotificationCenter *)center
didReceiveNotificationResponse:(UNNotificationResponse *)response
         withCompletionHandler:(void (^)(void))completionHandler {
    @try {
        tether_un_click_cb_t cb = g_click_cb;
        if (cb != NULL) {
            NSDictionary *info = response.notification.request.content.userInfo;
            NSString *taskId = [info[@"task_id"] isKindOfClass:[NSString class]] ? info[@"task_id"] : @"";
            NSString *sessionId = [info[@"session_id"] isKindOfClass:[NSString class]] ? info[@"session_id"] : @"";
            char *taskCopy = strdup([taskId UTF8String] ?: "");
            char *sessionCopy = strdup([sessionId UTF8String] ?: "");
            dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
                cb(taskCopy, sessionCopy);
                free(taskCopy);
                free(sessionCopy);
            });
        }
    } @catch (NSException *ex) {
        (void)ex;
    }
    completionHandler();
}

@end

void tether_un_init(tether_un_click_cb_t click_cb) {
    g_click_cb = click_cb;
    if (!tether_un_is_bundled_app()) return;
    @autoreleasepool {
        @try {
            UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
            center.delegate = [TetherUNNotificationDelegate sharedDelegate];
        } @catch (NSException *ex) {
            (void)ex;
        }
    }
}

char *tether_un_auth_status(void) {
    if (!tether_un_is_bundled_app()) {
        return strdup("unsupported");
    }
    @autoreleasepool {
        @try {
            UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
            __block NSString *statusStr = @"not_determined";
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            [center getNotificationSettingsWithCompletionHandler:^(UNNotificationSettings *settings) {
                statusStr = tether_un_status_to_string(settings.authorizationStatus);
                dispatch_semaphore_signal(sem);
            }];
            dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(2 * NSEC_PER_SEC)));
            return tether_un_strdup(statusStr);
        } @catch (NSException *ex) {
            (void)ex;
            return strdup("unsupported");
        }
    }
}

char *tether_un_request_auth(void) {
    if (!tether_un_is_bundled_app()) {
        return strdup("unsupported");
    }
    @autoreleasepool {
        @try {
            UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
            if (!center.delegate) {
                center.delegate = [TetherUNNotificationDelegate sharedDelegate];
            }
            UNAuthorizationOptions opts = UNAuthorizationOptionAlert | UNAuthorizationOptionSound | UNAuthorizationOptionBadge;
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            [center requestAuthorizationWithOptions:opts completionHandler:^(BOOL granted, NSError * _Nullable error) {
                (void)granted;
                (void)error;
                dispatch_semaphore_signal(sem);
            }];
            dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(15 * NSEC_PER_SEC)));
            return tether_un_auth_status();
        } @catch (NSException *ex) {
            (void)ex;
            return strdup("unsupported");
        }
    }
}

char *tether_un_deliver(
    const char *identifier,
    const char *title,
    const char *subtitle,
    const char *body,
    int sound,
    const char *task_id,
    const char *session_id
) {
    if (!tether_un_is_bundled_app()) {
        return strdup("Notifications require a bundled .app process.");
    }
    @autoreleasepool {
        @try {
            UNUserNotificationCenter *center = [UNUserNotificationCenter currentNotificationCenter];
            if (!center.delegate) {
                center.delegate = [TetherUNNotificationDelegate sharedDelegate];
            }

            UNMutableNotificationContent *content = [[UNMutableNotificationContent alloc] init];
            content.title = (title && title[0] != '\0') ? [NSString stringWithUTF8String:title] : @"Tether";
            if (subtitle && subtitle[0] != '\0') {
                content.subtitle = [NSString stringWithUTF8String:subtitle];
            }
            content.body = (body && body[0] != '\0') ? [NSString stringWithUTF8String:body] : @"";
            if (sound) {
                content.sound = [UNNotificationSound defaultSound];
            }
            if (@available(macOS 12.0, *)) {
                content.interruptionLevel = UNNotificationInterruptionLevelActive;
            }

            NSMutableDictionary *userInfo = [NSMutableDictionary dictionary];
            if (task_id && task_id[0] != '\0') {
                userInfo[@"task_id"] = [NSString stringWithUTF8String:task_id];
            }
            if (session_id && session_id[0] != '\0') {
                userInfo[@"session_id"] = [NSString stringWithUTF8String:session_id];
            }
            content.userInfo = userInfo;

            NSString *reqId = (identifier && identifier[0] != '\0')
                ? [NSString stringWithUTF8String:identifier]
                : [[NSUUID UUID] UUIDString];

            UNNotificationRequest *request = [UNNotificationRequest requestWithIdentifier:reqId
                                                                                  content:content
                                                                                  trigger:nil];

            __block NSString *errMsg = nil;
            dispatch_semaphore_t sem = dispatch_semaphore_create(0);
            [center addNotificationRequest:request withCompletionHandler:^(NSError * _Nullable error) {
                if (error != nil) {
                    errMsg = error.localizedDescription ?: @"Failed to schedule notification";
                }
                dispatch_semaphore_signal(sem);
            }];
            dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(3 * NSEC_PER_SEC)));
            return errMsg ? tether_un_strdup(errMsg) : NULL;
        } @catch (NSException *ex) {
            return tether_un_strdup(ex.reason ?: @"Exception while delivering notification");
        }
    }
}

void tether_un_free_string(char *ptr) {
    if (ptr) free(ptr);
}
