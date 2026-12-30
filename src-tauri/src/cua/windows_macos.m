#import <AppKit/AppKit.h>
#import <WebKit/WebKit.h>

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
