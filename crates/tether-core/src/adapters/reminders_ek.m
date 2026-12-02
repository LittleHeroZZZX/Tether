#import <Foundation/Foundation.h>
#import <EventKit/EventKit.h>
#import <CoreGraphics/CoreGraphics.h>
#import <ApplicationServices/ApplicationServices.h>
#include <stdlib.h>
#include <string.h>

int tether_ax_is_trusted(void) {
    return AXIsProcessTrusted() ? 1 : 0;
}

int tether_ax_request_prompt(void) {
    @autoreleasepool {
        NSDictionary *opts = @{ (__bridge id)kAXTrustedCheckOptionPrompt : @YES };
        return AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)opts) ? 1 : 0;
    }
}

static EKEventStore *tether_shared_store(void) {
    static EKEventStore *store = nil;
    static dispatch_once_t onceToken;
    dispatch_once(&onceToken, ^{
        store = [[EKEventStore alloc] init];
    });
    return store;
}

static char *tether_strdup_ns(NSString *str) {
    if (!str) return NULL;
    const char *utf8 = [str UTF8String];
    if (!utf8) return NULL;
    return strdup(utf8);
}

static char *tether_json_cstr(id obj) {
    if (!obj) return strdup("null");
    NSError *err = nil;
    NSData *data = [NSJSONSerialization dataWithJSONObject:obj options:0 error:&err];
    if (!data || err) return strdup("null");
    NSString *s = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    return tether_strdup_ns(s);
}

static NSString *tether_iso_from_date(NSDate *date) {
    if (!date) return nil;
    NSISO8601DateFormatter *fmt = [[NSISO8601DateFormatter alloc] init];
    fmt.formatOptions = NSISO8601DateFormatWithInternetDateTime | NSISO8601DateFormatWithFractionalSeconds;
    return [fmt stringFromDate:date];
}

static NSDate *tether_date_from_iso(NSString *str) {
    if (!str || str.length == 0) return nil;
    NSISO8601DateFormatter *fmt1 = [[NSISO8601DateFormatter alloc] init];
    fmt1.formatOptions = NSISO8601DateFormatWithInternetDateTime | NSISO8601DateFormatWithFractionalSeconds;
    NSDate *d = [fmt1 dateFromString:str];
    if (d) return d;
    NSISO8601DateFormatter *fmt2 = [[NSISO8601DateFormatter alloc] init];
    fmt2.formatOptions = NSISO8601DateFormatWithInternetDateTime;
    return [fmt2 dateFromString:str];
}

static NSString *tether_hex_from_cgcolor(CGColorRef color) {
    if (!color) return @"#71717a";
    CGColorSpaceRef rgb = CGColorSpaceCreateDeviceRGB();
    CGColorRef converted = CGColorCreateCopyByMatchingToColorSpace(rgb, kCGRenderingIntentDefault, color, NULL);
    CGColorSpaceRelease(rgb);
    const CGFloat *comps = converted ? CGColorGetComponents(converted) : CGColorGetComponents(color);
    size_t n = converted ? CGColorGetNumberOfComponents(converted) : CGColorGetNumberOfComponents(color);
    int r = 113, g = 113, b = 122;
    if (comps && n >= 3) {
        r = (int)llround(fmax(0.0, fmin(1.0, comps[0])) * 255.0);
        g = (int)llround(fmax(0.0, fmin(1.0, comps[1])) * 255.0);
        b = (int)llround(fmax(0.0, fmin(1.0, comps[2])) * 255.0);
    }
    if (converted) CGColorRelease(converted);
    return [NSString stringWithFormat:@"#%02x%02x%02x", r, g, b];
}

static NSString *tether_auth_status_string(void) {
    EKAuthorizationStatus st = [EKEventStore authorizationStatusForEntityType:EKEntityTypeReminder];
    if (@available(macOS 14.0, *)) {
        if (st == EKAuthorizationStatusFullAccess) return @"authorized";
        if (st == EKAuthorizationStatusWriteOnly) return @"denied";
    }
    switch (st) {
        case EKAuthorizationStatusAuthorized: return @"authorized";
        case EKAuthorizationStatusNotDetermined: return @"not_determined";
        case EKAuthorizationStatusRestricted: return @"restricted";
        case EKAuthorizationStatusDenied: return @"denied";
        default: return @"not_determined";
    }
}

static NSDictionary *tether_reminder_to_dict(EKReminder *rem) {
    NSString *extId = rem.calendarItemExternalIdentifier ?: rem.calendarItemIdentifier ?: @"";
    NSString *localId = rem.calendarItemIdentifier ?: @"";
    NSString *listId = rem.calendar.calendarIdentifier ?: @"";
    NSString *title = rem.title ?: @"";
    NSString *notes = rem.notes ?: @"";
    NSString *dueIso = nil;
    if (rem.dueDateComponents) {
        NSCalendar *cal = [NSCalendar currentCalendar];
        NSDate *dueDate = [cal dateFromComponents:rem.dueDateComponents];
        if (dueDate) dueIso = tether_iso_from_date(dueDate);
    }
    NSString *modIso = tether_iso_from_date(rem.lastModifiedDate ?: rem.creationDate);
    return @{
        @"id": extId,
        @"local_id": localId,
        @"list_id": listId,
        @"title": title,
        @"notes": notes,
        @"completed": (rem.completed ? @YES : @NO),
        @"priority": @((long)rem.priority),
        @"due_at": dueIso ?: [NSNull null],
        @"modified_at": modIso ?: [NSNull null],
    };
}

void tether_ek_free_string(char *ptr) {
    if (ptr) free(ptr);
}

char *tether_ek_auth_status(void) {
    @autoreleasepool {
        return tether_strdup_ns(tether_auth_status_string());
    }
}

char *tether_ek_request_access(void) {
    @autoreleasepool {
        EKEventStore *store = tether_shared_store();
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        __block BOOL grantedResult = NO;
        if (@available(macOS 14.0, *)) {
            [store requestFullAccessToRemindersWithCompletion:^(BOOL granted, NSError * _Nullable error) {
                (void)error;
                grantedResult = granted;
                dispatch_semaphore_signal(sem);
            }];
        } else {
            [store requestAccessToEntityType:EKEntityTypeReminder completion:^(BOOL granted, NSError * _Nullable error) {
                (void)error;
                grantedResult = granted;
                dispatch_semaphore_signal(sem);
            }];
        }
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(30 * NSEC_PER_SEC)));
        (void)grantedResult;
        [store reset];
        return tether_strdup_ns(tether_auth_status_string());
    }
}

char *tether_ek_list_lists(void) {
    @autoreleasepool {
        if (![tether_auth_status_string() isEqualToString:@"authorized"]) {
            return strdup("[]");
        }
        EKEventStore *store = tether_shared_store();
        NSArray<EKCalendar *> *cals = [store calendarsForEntityType:EKEntityTypeReminder];
        NSMutableArray *out = [NSMutableArray arrayWithCapacity:cals.count];
        for (EKCalendar *cal in cals) {
            [out addObject:@{
                @"id": cal.calendarIdentifier ?: @"",
                @"title": cal.title ?: @"",
                @"color": tether_hex_from_cgcolor(cal.CGColor),
            }];
        }
        return tether_json_cstr(out);
    }
}

char *tether_ek_create_list(const char *title_cstr) {
    @autoreleasepool {
        if (!title_cstr || ![tether_auth_status_string() isEqualToString:@"authorized"]) {
            return tether_json_cstr(@{@"error": @"Reminders access not authorized"});
        }
        NSString *title = [NSString stringWithUTF8String:title_cstr];
        EKEventStore *store = tether_shared_store();
        EKCalendar *cal = [EKCalendar calendarForEntityType:EKEntityTypeReminder eventStore:store];
        cal.title = title;
        EKCalendar *defaultCal = [store defaultCalendarForNewReminders];
        if (defaultCal && defaultCal.source) {
            cal.source = defaultCal.source;
        } else {
            for (EKSource *src in store.sources) {
                if (src.sourceType == EKSourceTypeCalDAV || src.sourceType == EKSourceTypeLocal) {
                    cal.source = src;
                    break;
                }
            }
            if (!cal.source && store.sources.count > 0) {
                cal.source = store.sources.firstObject;
            }
        }
        NSError *err = nil;
        BOOL ok = [store saveCalendar:cal commit:YES error:&err];
        if (!ok || err) {
            return tether_json_cstr(@{@"error": err.localizedDescription ?: @"Failed to create reminder list"});
        }
        return tether_json_cstr(@{
            @"id": cal.calendarIdentifier ?: @"",
            @"title": cal.title ?: @"",
            @"color": tether_hex_from_cgcolor(cal.CGColor),
        });
    }
}

char *tether_ek_fetch_reminders(const char *list_id_cstr) {
    @autoreleasepool {
        if (!list_id_cstr || ![tether_auth_status_string() isEqualToString:@"authorized"]) {
            return strdup("[]");
        }
        NSString *listId = [NSString stringWithUTF8String:list_id_cstr];
        EKEventStore *store = tether_shared_store();
        EKCalendar *cal = [store calendarWithIdentifier:listId];
        if (!cal) {
            return strdup("[]");
        }
        NSPredicate *pred = [store predicateForRemindersInCalendars:@[cal]];
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        __block NSArray<EKReminder *> *fetched = @[];
        [store fetchRemindersMatchingPredicate:pred completion:^(NSArray<EKReminder *> * _Nullable reminders) {
            fetched = reminders ?: @[];
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, (int64_t)(10 * NSEC_PER_SEC)));

        NSMutableArray *out = [NSMutableArray arrayWithCapacity:fetched.count];
        for (EKReminder *rem in fetched) {
            [out addObject:tether_reminder_to_dict(rem)];
        }
        return tether_json_cstr(out);
    }
}

static EKReminder *tether_find_reminder(EKEventStore *store, NSString *listId, NSString *remId) {
    if (!remId || remId.length == 0) return nil;
    EKCalendarItem *item = [store calendarItemWithIdentifier:remId];
    if ([item isKindOfClass:[EKReminder class]]) {
        return (EKReminder *)item;
    }
    NSArray<EKCalendarItem *> *extItems = [store calendarItemsWithExternalIdentifier:remId];
    for (EKCalendarItem *ci in extItems) {
        if ([ci isKindOfClass:[EKReminder class]]) {
            EKReminder *r = (EKReminder *)ci;
            if (!listId || listId.length == 0 || [r.calendar.calendarIdentifier isEqualToString:listId]) {
                return r;
            }
        }
    }
    return nil;
}

char *tether_ek_upsert_reminder(const char *json_cstr) {
    @autoreleasepool {
        if (!json_cstr || ![tether_auth_status_string() isEqualToString:@"authorized"]) {
            return tether_json_cstr(@{@"error": @"Reminders access not authorized"});
        }
        NSData *data = [NSData dataWithBytes:json_cstr length:strlen(json_cstr)];
        NSError *parseErr = nil;
        NSDictionary *dict = [NSJSONSerialization JSONObjectWithData:data options:0 error:&parseErr];
        if (![dict isKindOfClass:[NSDictionary class]] || parseErr) {
            return tether_json_cstr(@{@"error": @"Invalid JSON payload"});
        }

        EKEventStore *store = tether_shared_store();
        NSString *listId = [dict[@"list_id"] isKindOfClass:[NSString class]] ? dict[@"list_id"] : nil;
        NSString *remId = [dict[@"id"] isKindOfClass:[NSString class]] ? dict[@"id"] : nil;
        NSString *localId = [dict[@"local_id"] isKindOfClass:[NSString class]] ? dict[@"local_id"] : nil;

        EKCalendar *cal = listId.length > 0 ? [store calendarWithIdentifier:listId] : [store defaultCalendarForNewReminders];
        if (!cal) {
            return tether_json_cstr(@{@"error": @"Target reminder list not found"});
        }

        EKReminder *rem = tether_find_reminder(store, listId, localId ?: remId);
        if (!rem && remId && localId && ![remId isEqualToString:localId]) {
            rem = tether_find_reminder(store, listId, remId);
        }
        if (!rem) {
            rem = [EKReminder reminderWithEventStore:store];
            rem.calendar = cal;
        } else if (listId.length > 0 && ![rem.calendar.calendarIdentifier isEqualToString:listId]) {
            rem.calendar = cal;
        }

        if ([dict[@"title"] isKindOfClass:[NSString class]]) {
            rem.title = dict[@"title"];
        }
        if ([dict[@"notes"] isKindOfClass:[NSString class]]) {
            NSString *n = dict[@"notes"];
            rem.notes = n.length > 0 ? n : nil;
        }
        if ([dict[@"completed"] isKindOfClass:[NSNumber class]]) {
            BOOL comp = [dict[@"completed"] boolValue];
            rem.completed = comp;
            rem.completionDate = comp ? [NSDate date] : nil;
        }
        if ([dict[@"priority"] isKindOfClass:[NSNumber class]]) {
            rem.priority = [dict[@"priority"] integerValue];
        }
        id dueObj = dict[@"due_at"];
        if (dueObj == [NSNull null]) {
            rem.dueDateComponents = nil;
        } else if ([dueObj isKindOfClass:[NSString class]]) {
            NSDate *dueDate = tether_date_from_iso((NSString *)dueObj);
            if (dueDate) {
                NSCalendar *gcal = [NSCalendar currentCalendar];
                rem.dueDateComponents = [gcal components:(NSCalendarUnitYear | NSCalendarUnitMonth | NSCalendarUnitDay | NSCalendarUnitHour | NSCalendarUnitMinute) fromDate:dueDate];
            }
        }

        NSError *saveErr = nil;
        BOOL ok = [store saveReminder:rem commit:YES error:&saveErr];
        if (!ok || saveErr) {
            return tether_json_cstr(@{@"error": saveErr.localizedDescription ?: @"Failed to save reminder"});
        }
        return tether_json_cstr(tether_reminder_to_dict(rem));
    }
}

char *tether_ek_delete_reminder(const char *rem_id_cstr, const char *list_id_cstr) {
    @autoreleasepool {
        if (!rem_id_cstr || ![tether_auth_status_string() isEqualToString:@"authorized"]) {
            return tether_json_cstr(@{@"deleted": @NO});
        }
        NSString *remId = [NSString stringWithUTF8String:rem_id_cstr];
        NSString *listId = list_id_cstr ? [NSString stringWithUTF8String:list_id_cstr] : nil;
        EKEventStore *store = tether_shared_store();
        EKReminder *rem = tether_find_reminder(store, listId, remId);
        if (!rem) {
            return tether_json_cstr(@{@"deleted": @NO});
        }
        NSError *err = nil;
        BOOL ok = [store removeReminder:rem commit:YES error:&err];
        return tether_json_cstr(@{@"deleted": ((ok && !err) ? @YES : @NO)});
    }
}
