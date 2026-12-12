// A short-lived Sparkle driver. A probe can only return a version. The desktop
// starts an install driver only after approval and an exclusive idle-profile lock.
#import <Sparkle/Sparkle.h>

@interface Driver : NSObject <SPUUserDriver, SPUUpdaterDelegate>
@property (copy) NSString *approved;
@end

static void fail(NSString *message) {
    fprintf(stderr, "%s\n", message.UTF8String);
    exit(1);
}

@implementation Driver
- (BOOL)updater:(SPUUpdater *)updater mayPerformUpdateCheck:(SPUUpdateCheck)kind error:(NSError **)error {
    return kind == (self.approved ? SPUUpdateCheckUpdates : SPUUpdateCheckUpdateInformation);
}
- (void)updater:(SPUUpdater *)updater didFindValidUpdate:(SUAppcastItem *)item {
    if (!self.approved) {
        puts(item.versionString.UTF8String);
        exit(0);
    }
}
- (void)updater:(SPUUpdater *)updater didFinishUpdateCycleForUpdateCheck:(SPUUpdateCheck)kind error:(NSError *)error {
    if (error && (error.code != SUNoUpdateError || self.approved)) fail(error.localizedDescription);
    exit(0);
}
- (void)showUpdateFoundWithAppcastItem:(SUAppcastItem *)item state:(SPUUserUpdateState *)state reply:(void (^)(SPUUserUpdateChoice))reply {
    if (![item.versionString isEqualToString:self.approved] || item.informationOnlyUpdate)
        fail(@"The available update changed. Check again.");
    reply(SPUUserUpdateChoiceInstall);
}
- (void)showReadyToInstallAndRelaunch:(void (^)(SPUUserUpdateChoice))reply {
    if (!self.approved) fail(@"Missing update approval.");
    reply(SPUUserUpdateChoiceInstall);
}
- (void)showUpdateNotFoundWithError:(NSError *)error acknowledgement:(void (^)(void))ack { ack(); }
- (void)showUpdaterError:(NSError *)error acknowledgement:(void (^)(void))ack { fail(error.localizedDescription); }
- (void)showUpdateInstalledAndRelaunched:(BOOL)relaunched acknowledgement:(void (^)(void))ack { ack(); }
- (void)showUpdatePermissionRequest:(SPUUpdatePermissionRequest *)request reply:(void (^)(SUUpdatePermissionResponse *))reply {
    fail(@"Unexpected scheduled update check.");
}
- (void)showUserInitiatedUpdateCheckWithCancellation:(void (^)(void))cancel {}
- (void)showUpdateReleaseNotesWithDownloadData:(SPUDownloadData *)data {}
- (void)showUpdateReleaseNotesFailedToDownloadWithError:(NSError *)error {}
- (void)showDownloadInitiatedWithCancellation:(void (^)(void))cancel {}
- (void)showDownloadDidReceiveExpectedContentLength:(uint64_t)length {}
- (void)showDownloadDidReceiveDataOfLength:(uint64_t)length {}
- (void)showDownloadDidStartExtractingUpdate {}
- (void)showExtractionReceivedProgress:(double)progress {}
- (void)showInstallingUpdateWithApplicationTerminated:(BOOL)terminated retryTerminatingApplication:(void (^)(void))retry {}
- (void)dismissUpdateInstallation {}
@end

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        if (argc != 2 && argc != 3) fail(@"Expected a bundle and optional approved version.");
        NSBundle *host = [NSBundle bundleWithPath:@(argv[1])];
        if (!host || ![host.bundleIdentifier isEqualToString:@"org.popcateum.lollipop"]) fail(@"Invalid Lollipop bundle.");
        __attribute__((objc_precise_lifetime)) Driver *driver = [Driver new];
        if (argc == 3) driver.approved = @(argv[2]);
        __attribute__((objc_precise_lifetime)) SPUUpdater *updater =
            [[SPUUpdater alloc] initWithHostBundle:host applicationBundle:host userDriver:driver delegate:driver];
        NSError *error = nil;
        if (![updater startUpdater:&error]) fail(error.localizedDescription);
        if (driver.approved) [updater checkForUpdates];
        else [updater checkForUpdateInformation];
        [[NSRunLoop currentRunLoop] run];
    }
    return 1;
}
