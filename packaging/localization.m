#import <Foundation/Foundation.h>

void nekora_set_language(const char *language) {
    @autoreleasepool {
        // Set this before the first bundle lookup so AppKit and Sparkle use it too.
        NSUserDefaults *defaults = NSUserDefaults.standardUserDefaults;
        NSMutableDictionary *arguments = [[defaults volatileDomainForName:NSArgumentDomain] mutableCopy];
        arguments[@"AppleLanguages"] = @[[NSString stringWithUTF8String:language]];
        [defaults setVolatileDomain:arguments forName:NSArgumentDomain];
    }
}

bool nekora_uses_japanese(void) {
    @autoreleasepool {
        NSBundle *bundle = NSBundle.mainBundle;
        NSArray<NSString *> *localizations = bundle.preferredLocalizations;
        // A standalone binary (cargo run) has no bundle localization metadata.
        if (bundle.infoDictionary[@"CFBundleLocalizations"] == nil) {
            localizations = [NSBundle preferredLocalizationsFromArray:@[@"en", @"ja"]
                                                      forPreferences:NSLocale.preferredLanguages];
        }
        return [localizations.firstObject isEqualToString:@"ja"];
    }
}
