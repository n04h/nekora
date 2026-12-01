#import <Foundation/Foundation.h>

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
