#import <AppKit/AppKit.h>
#import <Sparkle/Sparkle.h>

extern bool nekora_uses_japanese(void);

// All entry points run on the AppKit main thread, including Sparkle delegate calls.
@interface NekoraUpdateDelegate : NSObject <SPUUpdaterDelegate>
@property(nonatomic) BOOL gitBusy;
@end

@implementation NekoraUpdateDelegate
- (BOOL)updaterShouldRelaunchApplication:(SPUUpdater *)updater {
    if (!self.gitBusy) return YES;
    dispatch_async(dispatch_get_main_queue(), ^{
        NSAlert *alert = [[NSAlert alloc] init];
        if (nekora_uses_japanese()) {
            alert.messageText = @"Git操作の完了後にアップデートできます";
            alert.informativeText = @"操作が終わってから、Nekoraメニューの「アップデートを確認…」を選んでください。";
        } else {
            alert.messageText = @"An update can be installed after the Git operation finishes";
            alert.informativeText = @"When the operation finishes, choose Check for Updates… from the Nekora menu.";
        }
        [alert runModal];
    });
    return NO;
}
@end

static SPUStandardUpdaterController *controller;
static NekoraUpdateDelegate *updateDelegate;

void nekora_updater_start(void) {
    updateDelegate = [NekoraUpdateDelegate new];
    controller = [[SPUStandardUpdaterController alloc] initWithUpdaterDelegate:updateDelegate
                                                            userDriverDelegate:nil];
}

void nekora_updater_check(void) {
    if (controller.updater.canCheckForUpdates) [controller checkForUpdates:nil];
}

bool nekora_updater_automatic(void) {
    return controller.updater.automaticallyChecksForUpdates;
}

void nekora_updater_set_automatic(bool enabled) {
    controller.updater.automaticallyChecksForUpdates = enabled;
}

void nekora_updater_git_busy(bool busy) {
    updateDelegate.gitBusy = busy;
}
