#import <Cocoa/Cocoa.h>
#import <Carbon/Carbon.h>
#import <mach/mach.h>

// winit owns NSApp.delegate. Register for document events before AppKit
// delivers the launch event, and leave the event loop and window to winit.
extern void lowerleaf_open(const char *path, bool additional);
extern void lowerleaf_action(size_t tag);
extern void lowerleaf_finish_input(void);

@interface LowerleafEvents : NSObject
@end

static LowerleafEvents *events;
static NSMenu *menu;
static NSMutableArray<NSMenuItem *> *items;

// A miniaturized editor is no longer NSApp.mainWindow. Finder and Quit
// still address it, and a pending save prompt needs a visible window.
static NSWindow *revealEditor(void) {
    NSWindow *window = NSApp.mainWindow;
    if (!window) {
        for (NSWindow *candidate in NSApp.windows) {
            if (candidate.miniaturized && ![candidate isKindOfClass:NSPanel.class]) {
                window = candidate;
                break;
            }
        }
    }
    if (NSApp.hidden) [NSApp unhide:nil];
    if (window.miniaturized) [window deminiaturize:nil];
    [window makeKeyAndOrderFront:nil];
    return window;
}

// The editor restores the original selection when the user leaves a
// composition. Discard winit's matching system candidate before focus or
// the caret moves, or Pinyin will resume the hidden syllables at a new
// location. Don't interfere with the candidate panel or AppKit fields.
static id<NSTextInputClient> composition(NSWindow *window) {
    NSView *view = window.contentView;
    if (window.firstResponder != view || ![view conformsToProtocol:@protocol(NSTextInputClient)]) return nil;
    id<NSTextInputClient> client = (id<NSTextInputClient>)view;
    return client.hasMarkedText ? client : nil;
}

// A disabled shortcut such as Save can still reach interpretKeyEvents:
// and append a letter to Pinyin. Account for custom bindings, leaving
// AppKit's Hide, Minimize, Quit and system shortcuts alone.
static BOOL editorShortcut(NSEvent *event) {
    NSString *key = [event charactersByApplyingModifiers:0].lowercaseString;
    if (!key.length) return NO;
    if (key.length == 1 && [NSCharacterSet.alphanumericCharacterSet
                            characterIsMember:[key characterAtIndex:0]]) {
        return (event.modifierFlags & NSEventModifierFlagShift) ||
               ![@[@"h", @"m", @"q"] containsObject:key];
    }
    for (NSMenuItem *item in items) {
        if ([item.keyEquivalent isEqualToString:key]) return YES;
    }
    return NO;
}

@implementation LowerleafEvents
- (void)willLaunch:(NSNotification *)note {
    NSAppleEventManager *manager = NSAppleEventManager.sharedAppleEventManager;
    [manager setEventHandler:self andSelector:@selector(openDocuments:reply:)
               forEventClass:kCoreEventClass andEventID:kAEOpenDocuments];
    [manager setEventHandler:self andSelector:@selector(quit:reply:)
               forEventClass:kCoreEventClass andEventID:kAEQuitApplication];
    [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskLeftMouseDown | NSEventMaskKeyDown
        handler:^NSEvent *(NSEvent *event) {
        if (event.type == NSEventTypeLeftMouseDown) {
            id<NSTextInputClient> client = composition(event.window);
            if (client) {
                [client unmarkText];
                [event.window.contentView.inputContext handleEvent:event];
            }
        } else if ((event.modifierFlags & NSEventModifierFlagCommand) &&
                   !(event.modifierFlags & NSEventModifierFlagControl) &&
                   composition(event.window ?: NSApp.keyWindow) && editorShortcut(event)) {
            lowerleaf_finish_input();
            return nil;
        }
        return event;
    }];
}
- (void)openDocuments:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply {
    NSAppleEventDescriptor *files = [event paramDescriptorForKeyword:keyDirectObject];
    bool additional = false;
    for (NSInteger i = 1; i <= files.numberOfItems; i++) {
        NSURL *url = [[files descriptorAtIndex:i] coerceToDescriptorType:typeFileURL].fileURLValue;
        if (!url.isFileURL) continue;
        lowerleaf_open(url.fileSystemRepresentation, additional);
        additional = true;
    }
    revealEditor();
}
- (void)quit:(NSAppleEventDescriptor *)event reply:(NSAppleEventDescriptor *)reply {
    [self requestClose:nil];
}
- (void)requestClose:(id)sender {
    // Use the same cancellable close request as the red traffic light.
    if (NSApp.modalWindow) {
        [NSApp.modalWindow cancelOperation:sender];
        return;
    }
    [revealEditor() performClose:nil];
}
- (void)resignKey:(NSNotification *)note {
    [composition(note.object) unmarkText];
}
// NSSavePanel runs its own event loop. Let the responder chain deliver
// standard editing commands to its field editor, including remote panels.
- (void)keyWindowChanged:(NSNotification *)note {
    BOOL panel = [note.object isKindOfClass:NSSavePanel.class];
    for (NSMenuItem *item in items) {
        if (!item.representedObject) continue;
        item.target = panel ? nil : self;
        item.action = panel ? NSSelectorFromString(item.representedObject) : @selector(invoke:);
    }
}
- (void)invoke:(NSMenuItem *)sender {
    if (NSApp.modalWindow || NSApp.keyWindow != NSApp.mainWindow) return;
    if (sender.representedObject && composition(NSApp.keyWindow)) {
        lowerleaf_finish_input();
        return;
    }
    NSEvent *event = NSApp.currentEvent;
    // Keep keyboard input in winit's event stream (including IME, undo,
    // clipboard and focused text fields). Only mouse menu picks need a tag.
    if (event.type == NSEventTypeKeyDown && (event.modifierFlags & NSEventModifierFlagCommand)) {
        [NSApp.keyWindow.firstResponder keyDown:event];
    } else {
        lowerleaf_action(sender.tag);
    }
}
@end

void lowerleaf_input_committed(void) {
    // winit clears marked text at the end of keyDown:. Choosing a
    // candidate with the mouse delivers insertText: outside keyDown:.
    [composition(NSApp.keyWindow) unmarkText];
}

void lowerleaf_listen(void) {
    @autoreleasepool {
        events = [LowerleafEvents new];
        [NSNotificationCenter.defaultCenter addObserver:events selector:@selector(resignKey:)
            name:NSWindowDidResignKeyNotification object:nil];
        [NSNotificationCenter.defaultCenter addObserver:events selector:@selector(keyWindowChanged:)
            name:NSWindowDidBecomeKeyNotification object:nil];
        [NSNotificationCenter.defaultCenter addObserver:events selector:@selector(willLaunch:)
            name:NSApplicationWillFinishLaunchingNotification object:nil];
    }
}

bool lowerleaf_document(const char *path, bool edited) {
    NSWindow *window = NSApp.mainWindow;
    if (!window) return false;
    // Let AppKit display its standard dirty dot and the document proxy.
    // Never expose an untitled buffer's private staging directory.
    window.documentEdited = edited;
    window.representedURL = path ? [NSURL fileURLWithFileSystemRepresentation:path
        isDirectory:false relativeToURL:nil] : nil;
    return true;
}

void lowerleaf_reset_menu(bool chinese) {
    NSMenu *bar = NSApp.mainMenu;
    NSApp.windowsMenu = nil;
    while (bar.numberOfItems > 1) [bar removeItemAtIndex:1];
    menu = [bar itemAtIndex:0].submenu;
    for (NSMenuItem *item in menu.itemArray) {
        if (item.target == events && item.action == @selector(invoke:)) [menu removeItem:item];
        if (item.action == @selector(terminate:) || item.action == @selector(requestClose:)) {
            item.target = events;
            item.action = @selector(requestClose:);
            item.title = chinese ? @"退出 Lowerleaf" : @"Quit Lowerleaf";
        } else if (item.action == @selector(hide:)) item.title = chinese ? @"隐藏 Lowerleaf" : @"Hide Lowerleaf";
        else if (item.action == @selector(hideOtherApplications:)) item.title = chinese ? @"隐藏其他" : @"Hide Others";
        else if (item.action == @selector(unhideAllApplications:)) item.title = chinese ? @"全部显示" : @"Show All";
        else if (item.action == @selector(orderFrontStandardAboutPanel:)) item.title = chinese ? @"关于 Lowerleaf" : @"About Lowerleaf";
    }
    items = [NSMutableArray array];
}

void lowerleaf_menu(const char *title, bool nested) {
    if (!title) {
        menu = menu.supermenu;
        return;
    }
    NSMenu *parent = nested ? menu : NSApp.mainMenu;
    NSString *name = [NSString stringWithUTF8String:title];
    NSMenuItem *root = [parent addItemWithTitle:name action:nil keyEquivalent:@""];
    menu = [[NSMenu alloc] initWithTitle:name];
    menu.autoenablesItems = NO;
    root.submenu = menu;
}

void lowerleaf_item(const char *title, const char *key, bool shift, bool option) {
    if (!title) { [menu addItem:NSMenuItem.separatorItem]; return; }
    NSMenuItem *item = [[NSMenuItem alloc] initWithTitle:[NSString stringWithUTF8String:title]
        action:@selector(invoke:) keyEquivalent:[NSString stringWithUTF8String:key]];
    item.keyEquivalentModifierMask = NSEventModifierFlagCommand |
        (shift ? NSEventModifierFlagShift : 0) | (option ? NSEventModifierFlagOption : 0);
    item.target = events;
    if (!option && !shift) {
        NSDictionary *actions = @{@"a": @"selectAll:", @"x": @"cut:", @"c": @"copy:",
                                  @"v": @"paste:", @"z": @"undo:"};
        item.representedObject = actions[item.keyEquivalent];
    } else if (shift && [item.keyEquivalent isEqualToString:@"z"]) {
        item.representedObject = @"redo:";
    }
    item.tag = items.count;
    if (menu == [NSApp.mainMenu itemAtIndex:0].submenu) [menu insertItem:item atIndex:1];
    else [menu addItem:item];
    [items addObject:item];
}

void lowerleaf_window_menu(bool chinese) {
    lowerleaf_menu(chinese ? "窗口" : "Window", false);
    menu.autoenablesItems = YES;
    [menu addItemWithTitle:chinese ? @"最小化" : @"Minimize" action:@selector(performMiniaturize:) keyEquivalent:@"m"];
    [menu addItemWithTitle:chinese ? @"缩放" : @"Zoom" action:@selector(performZoom:) keyEquivalent:@""];
    NSMenuItem *full = [menu addItemWithTitle:chinese ? @"进入全屏幕" : @"Enter Full Screen"
                           action:@selector(toggleFullScreen:) keyEquivalent:@"f"];
    full.keyEquivalentModifierMask = NSEventModifierFlagControl | NSEventModifierFlagCommand;
    NSApp.windowsMenu = menu;
}

void lowerleaf_enable(size_t tag, bool enabled) {
    if (tag < items.count && items[tag].enabled != enabled) items[tag].enabled = enabled;
}

uint64_t lowerleaf_available_memory(void) {
    vm_statistics64_data_t stats = {0};
    mach_msg_type_number_t count = HOST_VM_INFO64_COUNT;
    mach_port_t host = mach_host_self();
    kern_return_t result = host_statistics64(host, HOST_VM_INFO64, (host_info64_t)&stats, &count);
    mach_port_deallocate(mach_task_self(), host);
    if (result != KERN_SUCCESS) return 0;
    // Speculative pages are already included in free_count.
    return ((uint64_t)stats.free_count + stats.inactive_count) * vm_page_size;
}
