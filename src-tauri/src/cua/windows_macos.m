#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>
#import <os/log.h>

void aipp_cua_diagnostic(const char *event) {
    os_log(OS_LOG_DEFAULT, "AIPP CUA %{public}s", event);
}

bool aipp_cua_workspace(void *handle, uint32_t number) {
    if (!handle || !NSThread.isMainThread || !number) return false;
    NSWindow *window = (__bridge NSWindow *)handle;
    return window.windowNumber == number && window.visible && window.onActiveSpace &&
        window.sharingType != NSWindowSharingNone && window.level == NSNormalWindowLevel;
}

static uint64_t aipp_cua_launch(NSRunningApplication *app) {
    return (uint64_t)(app.launchDate.timeIntervalSince1970 * 1000000.0);
}

static bool aipp_cua_regular(NSDictionary *info, CGRect *rect) {
    NSDictionary *bounds = info[(id)kCGWindowBounds];
    return bounds && [info[(id)kCGWindowLayer] intValue] == 0 &&
        [info[(id)kCGWindowSharingState] intValue] != kCGWindowSharingNone &&
        [info[(id)kCGWindowAlpha] doubleValue] > 0 &&
        CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)bounds, rect) &&
        rect->size.width >= 64 && rect->size.height >= 48;
}

CFDataRef aipp_cua_windows(void) {
    @autoreleasepool {
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly | kCGWindowListExcludeDesktopElements, kCGNullWindowID));
        NSMutableArray *items = [NSMutableArray array];
        for (NSDictionary *info in windows) {
            CGRect rect;
            if (!aipp_cua_regular(info, &rect)) continue;
            int32_t pid = [info[(id)kCGWindowOwnerPID] intValue];
            uint32_t number = [info[(id)kCGWindowNumber] unsignedIntValue];
            NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
            uint64_t launched = aipp_cua_launch(app);
            if (!number || pid <= 0 || !launched || app.activationPolicy != NSApplicationActivationPolicyRegular) continue;
            NSString *title = info[(id)kCGWindowName];
            NSString *name = app.localizedName ?: @"应用窗口";
            if (title.length) name = [name stringByAppendingFormat:@" · %@", title];
            [items addObject:@{@"id": @(number), @"pid": @(pid), @"launched": @(launched), @"name": name,
                @"bounds": @{@"x": @(lround(rect.origin.x)), @"y": @(lround(rect.origin.y)),
                    @"width": @(lround(rect.size.width)), @"height": @(lround(rect.size.height))}}];
        }
        return CFBridgingRetain([NSJSONSerialization dataWithJSONObject:items options:0 error:nil]);
    }
}

int32_t aipp_cua_window_state(uint32_t number, int32_t pid, uint64_t launched, CGRect *bounds) {
    @autoreleasepool {
        NSRunningApplication *app = [NSRunningApplication runningApplicationWithProcessIdentifier:pid];
        if (!launched || aipp_cua_launch(app) != launched || app.terminated) return -1;
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(kCGWindowListOptionIncludingWindow, number));
        NSDictionary *info = windows.firstObject;
        if (!info || [info[(id)kCGWindowNumber] unsignedIntValue] != number ||
            [info[(id)kCGWindowOwnerPID] intValue] != pid) return -1;
        if (app.hidden || ![info[(id)kCGWindowIsOnscreen] boolValue]) return 0;
        return aipp_cua_regular(info, bounds) ? 1 : -1;
    }
}

uint64_t aipp_cua_front_window(CGRect *bounds) {
    @autoreleasepool {
        int32_t pid = NSWorkspace.sharedWorkspace.frontmostApplication.processIdentifier;
        if (pid <= 0) return 0;
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly, kCGNullWindowID));
        for (NSDictionary *info in windows) {
            if ([info[(id)kCGWindowOwnerPID] intValue] != pid ||
                [info[(id)kCGWindowLayer] intValue] != 0 || ![info[(id)kCGWindowAlpha] doubleValue]) continue;
            if (bounds && !aipp_cua_regular(info, bounds)) return 0;
            return ((uint64_t)pid << 32) | [info[(id)kCGWindowNumber] unsignedIntValue];
        }
        return 0;
    }
}

bool aipp_cua_hit(int32_t x, int32_t y, uint32_t overlay, int32_t *pid, uint32_t *number, CGRect *bounds) {
    @autoreleasepool {
        NSArray *windows = CFBridgingRelease(CGWindowListCopyWindowInfo(
            kCGWindowListOptionOnScreenOnly, kCGNullWindowID));
        for (NSDictionary *info in windows) {
            uint32_t windowID = [info[(id)kCGWindowNumber] unsignedIntValue];
            int32_t owner = [info[(id)kCGWindowOwnerPID] intValue];
            if (windowID == overlay && owner == NSProcessInfo.processInfo.processIdentifier) continue;
            if (![info[(id)kCGWindowAlpha] doubleValue]) continue;
            NSDictionary *rect = info[(id)kCGWindowBounds];
            if (!rect || !CGRectMakeWithDictionaryRepresentation((__bridge CFDictionaryRef)rect, bounds)) return false;
            if (!CGRectContainsPoint(*bounds, CGPointMake(x, y))) continue;
            if (!windowID || owner <= 0 || [info[(id)kCGWindowLayer] intValue] != 0 ||
                [info[(id)kCGWindowSharingState] intValue] == kCGWindowSharingNone) return false;
            *pid = owner;
            *number = windowID;
            return true;
        }
        return false;
    }
}

int32_t aipp_cua_place(void *view, bool overlay, double left, double top, double width, double height) {
    @try {
        WKWebView *webView = (__bridge WKWebView *)view;
        NSWindow *window = webView.window;
        NSScreen *primary = NSScreen.screens.firstObject;
        if (!window || !primary || !NSThread.isMainThread) return -1;

        window.ignoresMouseEvents = overlay;
        window.hidesOnDeactivate = NO;
        window.hasShadow = NO;
        window.opaque = NO;
        window.backgroundColor = NSColor.clearColor;
        [webView setValue:@NO forKey:@"drawsBackground"];
        if (@available(macOS 12.0, *)) webView.underPageBackgroundColor = NSColor.clearColor;
        if ([[webView valueForKey:@"drawsBackground"] boolValue] || window.opaque ||
            window.ignoresMouseEvents != overlay) return -2;

        NSWindowCollectionBehavior behavior = NSWindowCollectionBehaviorCanJoinAllSpaces |
            NSWindowCollectionBehaviorFullScreenAuxiliary | NSWindowCollectionBehaviorIgnoresCycle |
            NSWindowCollectionBehaviorTransient;
        if (@available(macOS 13.0, *)) behavior |= NSWindowCollectionBehaviorCanJoinAllApplications;
        window.collectionBehavior = behavior;
        window.level = overlay ? NSStatusWindowLevel : NSStatusWindowLevel + 1;
        if (window.miniaturized) [window deminiaturize:nil];
        NSRect frame = NSMakeRect(left, NSMaxY(primary.frame) - top - height, width, height);
        [window setFrame:frame display:YES];
        [window orderFrontRegardless];
        return window.visible && window.onActiveSpace ? (int32_t)window.windowNumber : -3;
    } @catch (NSException *exception) {
        return -4;
    }
}
