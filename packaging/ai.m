#import <AppKit/AppKit.h>
#import <Security/Security.h>

typedef void (*KeyCallback)(void *, int32_t);

static NSDictionary *key_query(void) {
    return @{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: @"jp.n04h.nekora.ai",
        (__bridge id)kSecAttrAccount: @"OpenAI",
    };
}

static int32_t key_result(OSStatus status) {
    if (status == errSecSuccess) return 1;
    if (status == errSecItemNotFound) return 0;
    return -1;
}

int32_t nekora_ai_key_status(void) {
    @autoreleasepool {
        return key_result(SecItemCopyMatching((__bridge CFDictionaryRef)key_query(), NULL));
    }
}

int32_t nekora_ai_delete_key(void) {
    @autoreleasepool {
        OSStatus status = SecItemDelete((__bridge CFDictionaryRef)key_query());
        return status == errSecItemNotFound || status == errSecSuccess ? 0 : -1;
    }
}

static OSStatus save_key(NSData *key) {
    NSDictionary *query = key_query();
    NSDictionary *value = @{ (__bridge id)kSecValueData: key };
    OSStatus status = SecItemUpdate((__bridge CFDictionaryRef)query,
                                    (__bridge CFDictionaryRef)value);
    if (status == errSecItemNotFound) {
        NSMutableDictionary *item = [query mutableCopy];
        [item addEntriesFromDictionary:value];
        status = SecItemAdd((__bridge CFDictionaryRef)item, NULL);
        if (status == errSecDuplicateItem) {
            status = SecItemUpdate((__bridge CFDictionaryRef)query,
                                   (__bridge CFDictionaryRef)value);
        }
    }
    return status;
}

static BOOL valid_key(NSString *key) {
    if (![key hasPrefix:@"sk-"] || key.length <= 3 || key.length > 512) return NO;
    NSCharacterSet *allowed = [NSCharacterSet characterSetWithCharactersInString:
        @"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_"];
    return [key rangeOfCharacterFromSet:allowed.invertedSet].location == NSNotFound;
}

void nekora_ai_prompt_key(const char *save, const char *cancel, void *context, KeyCallback callback) {
    NSWindow *window = NSApp.keyWindow;
    if (!window || window.attachedSheet) {
        callback(context, -1);
        return;
    }
    NSAlert *alert = [NSAlert new];
    alert.messageText = @"OpenAI API Key";
    [alert addButtonWithTitle:@(save)];
    [alert addButtonWithTitle:@(cancel)];
    NSSecureTextField *field = [[NSSecureTextField alloc] initWithFrame:NSMakeRect(0, 0, 310, 24)];
    field.placeholderString = @"sk-…";
    alert.accessoryView = field;
    alert.window.initialFirstResponder = field;
    // Nekora uses GPUI shortcuts and has no native Edit menu to dispatch Paste.
    id pasteMonitor = [NSEvent addLocalMonitorForEventsMatchingMask:NSEventMaskKeyDown
                                                           handler:^NSEvent *(NSEvent *event) {
        NSEventModifierFlags modifiers = event.modifierFlags &
            (NSEventModifierFlagCommand | NSEventModifierFlagControl | NSEventModifierFlagOption | NSEventModifierFlagShift);
        if (event.window == alert.window && modifiers == NSEventModifierFlagCommand &&
            [event.charactersIgnoringModifiers.lowercaseString isEqualToString:@"v"] && field.currentEditor) {
            if ([NSApp sendAction:@selector(paste:) to:field.currentEditor from:field]) return nil;
        }
        return event;
    }];
    [alert beginSheetModalForWindow:window completionHandler:^(NSModalResponse response) {
        [NSEvent removeMonitor:pasteMonitor];
        if (response != NSAlertFirstButtonReturn) {
            callback(context, 0);
            return;
        }
        NSString *key = [field.stringValue stringByTrimmingCharactersInSet:
                         NSCharacterSet.whitespaceAndNewlineCharacterSet];
        field.stringValue = @"";
        if (!valid_key(key)) {
            callback(context, -2);
            return;
        }
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            OSStatus status = save_key([key dataUsingEncoding:NSUTF8StringEncoding]);
            callback(context, status == errSecSuccess ? 1 : -1);
        });
    }];
}
