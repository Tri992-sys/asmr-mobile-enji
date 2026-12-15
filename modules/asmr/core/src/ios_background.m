#import <Foundation/Foundation.h>
#import <Security/Security.h>
#import <UIKit/UIKit.h>
#import <objc/runtime.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

// The network transfer belongs to iOS, while extraction and importing remain
// in Rust.  The small C surface below deliberately carries no access token in
// any state file: a signed URL is handed directly to NSURLSession, which owns
// the active request and its system-managed resume data.

static NSString *const ASMRService = @"com.tri992.asmr.mobile.background-download";
static NSString *const ASMRKeychainService = @"com.tri992.asmr.mobile.baidu-credential";
static NSString *const ASMRTaskVersion = @"asmr-background-v1";
static NSString *const ASMRStateVersion = @"asmr-download-v1";

typedef void (*ASMRWakeCallback)(void);

static void ASMRSetError(char *buffer, size_t length, NSString *message) {
    if (buffer == NULL || length == 0) {
        return;
    }
    const char *text = (message ?: @"background download failed").UTF8String;
    if (text == NULL) {
        buffer[0] = '\0';
        return;
    }
    strlcpy(buffer, text, length);
}

static char *ASMRCopyString(NSString *string) {
    const char *text = (string ?: @"").UTF8String;
    if (text == NULL) {
        return strdup("");
    }
    return strdup(text);
}

static NSString *ASMRString(NSString *value) {
    return value == nil ? @"" : value;
}

static void ASMRCallOnMain(dispatch_block_t block) {
    if (NSThread.isMainThread) {
        block();
    } else {
        dispatch_async(dispatch_get_main_queue(), block);
    }
}

@class ASMRDownloadCoordinator;
static ASMRDownloadCoordinator *ASMRShared;
static ASMRWakeCallback ASMRWake;

@interface ASMRDownloadCoordinator : NSObject <NSURLSessionDelegate, NSURLSessionDownloadDelegate>
@property(nonatomic, strong) NSURLSession *session;
@property(nonatomic, strong) NSOperationQueue *delegateQueue;
@property(nonatomic, strong) NSMutableDictionary<NSString *, NSMutableDictionary *> *records;
@property(nonatomic, strong) NSMutableDictionary<NSString *, id> *completionHandlers;
@property(nonatomic, assign) BOOL started;
- (instancetype)init;
- (void)start;
- (void)installApplicationHandler;
- (NSURL *)root;
- (NSURL *)stateURL;
- (void)loadRecords;
- (void)saveRecords;
- (NSMutableDictionary *)recordForTask:(NSURLSessionTask *)task;
- (NSMutableDictionary *)recordFromDescription:(NSString *)description;
- (void)reconcile;
- (void)notifyRust;
@end

static NSDictionary *ASMRDecodeTaskDescription(NSString *description) {
    if (![description isKindOfClass:NSString.class]) {
        return nil;
    }
    NSData *data = [description dataUsingEncoding:NSUTF8StringEncoding];
    id value = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![value isKindOfClass:NSDictionary.class]) {
        return nil;
    }
    NSDictionary *dictionary = value;
    return [dictionary[@"version"] isEqual:ASMRTaskVersion] ? dictionary : nil;
}

static NSString *ASMREncodeTaskDescription(NSString *transfer, NSString *job, BOOL cellular) {
    NSDictionary *value = @{
        @"version": ASMRTaskVersion,
        @"transfer": transfer,
        @"job": job,
        @"cellular": @(cellular),
    };
    NSData *data = [NSJSONSerialization dataWithJSONObject:value options:0 error:nil];
    return [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
}

static void ASMRHandleEvents(id self, SEL command, UIApplication *application,
                             NSString *identifier, void (^completion)(void)) {
    (void)self;
    (void)command;
    (void)application;
    if (ASMRShared != nil && [identifier isEqual:ASMRService]) {
        @synchronized (ASMRShared) {
            ASMRShared.completionHandlers[identifier] = [completion copy];
        }
    } else if (completion != nil) {
        ASMRCallOnMain(completion);
    }
}

static BOOL ASMRLooksLikeZIP(NSURL *url) {
    NSFileHandle *file = [NSFileHandle fileHandleForReadingFromURL:url error:nil];
    if (file == nil) {
        return NO;
    }
    NSData *head = [file readDataOfLength:4];
    unsigned long long size = [file seekToEndOfFile];
    if (head.length < 4 || size < 22) {
        [file closeFile];
        return NO;
    }
    const unsigned char *bytes = head.bytes;
    BOOL local = bytes[0] == 'P' && bytes[1] == 'K' && bytes[2] == 3 && bytes[3] == 4;
    if (local) {
        [file closeFile];
        return YES;
    }
    unsigned long long tailSize = MIN((unsigned long long)65557, size);
    [file seekToFileOffset:size - tailSize];
    NSData *tail = [file readDataToEndOfFile];
    [file closeFile];
    NSRange marker = [tail rangeOfData:[NSData dataWithBytes:"PK\005\006" length:4]
                               options:NSDataSearchBackwards
                                 range:NSMakeRange(0, tail.length)];
    return marker.location != NSNotFound;
}

@implementation ASMRDownloadCoordinator

- (instancetype)init {
    if ((self = [super init])) {
        _records = [NSMutableDictionary new];
        _completionHandlers = [NSMutableDictionary new];
        _delegateQueue = [NSOperationQueue new];
        _delegateQueue.name = ASMRService;
        _delegateQueue.maxConcurrentOperationCount = 1;
        [self loadRecords];
    }
    return self;
}

- (void)start {
    @synchronized (self) {
        if (self.started) {
            return;
        }
        NSURLSessionConfiguration *configuration =
            [NSURLSessionConfiguration backgroundSessionConfigurationWithIdentifier:ASMRService];
        configuration.sessionSendsLaunchEvents = YES;
        configuration.discretionary = NO;
        configuration.waitsForConnectivity = YES;
        configuration.timeoutIntervalForRequest = 7 * 24 * 60 * 60;
        configuration.timeoutIntervalForResource = 14 * 24 * 60 * 60;
        self.session = [NSURLSession sessionWithConfiguration:configuration
                                                     delegate:self
                                                delegateQueue:self.delegateQueue];
        self.started = YES;
    }
    [self installApplicationHandler];
    [self reconcile];
}

- (void)installApplicationHandler {
    void (^install)(void) = ^{
        id<UIApplicationDelegate> delegate = UIApplication.sharedApplication.delegate;
        if (delegate == nil) {
            // A background launch may install its delegate immediately after
            // the application object is created.  One short retry is enough
            // to cover that first turn of the main run loop.
            dispatch_after(dispatch_time(DISPATCH_TIME_NOW, (int64_t)(0.1 * NSEC_PER_SEC)),
                           dispatch_get_main_queue(), ^{ [self installApplicationHandler]; });
            return;
        }
        Class type = object_getClass(delegate);
        SEL selector = @selector(application:handleEventsForBackgroundURLSession:completionHandler:);
        if (class_getInstanceMethod(type, selector) == NULL) {
            class_addMethod(type, selector, (IMP)ASMRHandleEvents, "v@:@@@?");
        }
    };
    ASMRCallOnMain(install);
}

- (NSURL *)root {
    NSURL *documents = [[NSFileManager defaultManager] URLsForDirectory:NSDocumentDirectory
                                                              inDomains:NSUserDomainMask].firstObject;
    return [[documents URLByAppendingPathComponent:@"ASMR" isDirectory:YES]
            URLByAppendingPathComponent:@".downloads" isDirectory:YES];
}

- (NSURL *)stateURL {
    return [[self root] URLByAppendingPathComponent:@"transfers.json"];
}

- (void)loadRecords {
    NSData *data = [NSData dataWithContentsOfURL:self.stateURL];
    if (data == nil) {
        return;
    }
    id value = [NSJSONSerialization JSONObjectWithData:data options:0 error:nil];
    if (![value isKindOfClass:NSDictionary.class]) {
        return;
    }
    NSDictionary *stored = value;
    if (![stored[@"version"] isEqual:ASMRStateVersion] ||
        ![stored[@"records"] isKindOfClass:NSDictionary.class]) {
        return;
    }
    for (NSString *key in stored[@"records"]) {
        id entry = stored[@"records"][key];
        if ([entry isKindOfClass:NSDictionary.class]) {
            self.records[key] = [entry mutableCopy];
        }
    }
}

- (void)saveRecords {
    NSDictionary *value = @{
        @"version": ASMRStateVersion,
        @"records": self.records,
    };
    NSData *data = [NSJSONSerialization dataWithJSONObject:value options:0 error:nil];
    if (data == nil) {
        return;
    }
    NSFileManager *manager = [NSFileManager defaultManager];
    [manager createDirectoryAtURL:self.root withIntermediateDirectories:YES attributes:nil error:nil];
    [data writeToURL:self.stateURL options:NSDataWritingAtomic error:nil];
}

- (NSMutableDictionary *)recordFromDescription:(NSString *)description {
    NSDictionary *task = ASMRDecodeTaskDescription(description);
    NSString *transfer = ASMRString(task[@"transfer"]);
    NSString *job = ASMRString(task[@"job"]);
    if (transfer.length == 0 || job.length == 0) {
        return nil;
    }
    NSMutableDictionary *existing = self.records[transfer];
    if (existing != nil) {
        return existing;
    }
    NSMutableDictionary *record = [@{
        @"transfer": transfer,
        @"job": job,
        @"allow_cellular": task[@"cellular"] ?: @YES,
        @"phase": @"running",
        @"bytes": @0,
        @"expected": @0,
        @"message": @"正在从百度网盘下载",
        @"error_kind": @"",
        @"created": @([NSDate date].timeIntervalSince1970),
    } mutableCopy];
    self.records[transfer] = record;
    return record;
}

- (NSMutableDictionary *)recordForTask:(NSURLSessionTask *)task {
    return [self recordFromDescription:task.taskDescription];
}

- (void)reconcile {
    NSURLSession *session = nil;
    @synchronized (self) {
        session = self.session;
    }
    if (session == nil) {
        return;
    }
    [session getAllTasksWithCompletionHandler:^(NSArray<__kindof NSURLSessionTask *> *tasks) {
        @synchronized (self) {
            NSMutableSet<NSString *> *live = [NSMutableSet new];
            for (NSURLSessionTask *task in tasks) {
                NSMutableDictionary *record = [self recordForTask:task];
                if (record == nil) {
                    continue;
                }
                NSString *transfer = record[@"transfer"];
                [live addObject:transfer];
                record[@"task"] = @(task.taskIdentifier);
                record[@"phase"] = @"running";
                record[@"bytes"] = @(MAX(task.countOfBytesReceived, (int64_t)0));
                if (task.countOfBytesExpectedToReceive > 0) {
                    record[@"expected"] = @(task.countOfBytesExpectedToReceive);
                }
            }
            NSFileManager *manager = [NSFileManager defaultManager];
            for (NSString *transfer in self.records) {
                NSMutableDictionary *record = self.records[transfer];
                NSString *phase = record[@"phase"];
                if ([phase isEqual:@"running"] && ![live containsObject:transfer]) {
                    NSURL *file = [[self root] URLByAppendingPathComponent:
                                   [transfer stringByAppendingString:@".zip"]];
                    if ([manager fileExistsAtPath:file.path]) {
                        record[@"phase"] = @"completed";
                        NSNumber *fileSize = [manager attributesOfItemAtPath:file.path error:nil][NSFileSize];
                        record[@"total"] = fileSize ?: @0;
                        record[@"message"] = @"下载完成，等待导入音乐库";
                    } else if (![record[@"final"] boolValue]) {
                        record[@"phase"] = @"interrupted";
                        record[@"error_kind"] = @"interrupted";
                        record[@"message"] = @"下载被中断，请重新连接后继续";
                    }
                }
            }
            [self saveRecords];
        }
        [self notifyRust];
    }];
}

- (void)notifyRust {
    ASMRWakeCallback callback = ASMRWake;
    if (callback != NULL) {
        callback();
    }
}

- (void)URLSession:(NSURLSession *)session
          downloadTask:(NSURLSessionDownloadTask *)downloadTask
             didWriteData:(int64_t)bytesWritten
        totalBytesWritten:(int64_t)totalBytesWritten
totalBytesExpectedToWrite:(int64_t)totalBytesExpectedToWrite {
    (void)session;
    (void)bytesWritten;
    @synchronized (self) {
        NSMutableDictionary *record = [self recordForTask:downloadTask];
        if (record == nil) {
            return;
        }
        NSNumber *old = record[@"bytes"] ?: @0;
        if (totalBytesExpectedToWrite > 0) {
            record[@"expected"] = @(totalBytesExpectedToWrite);
        }
        record[@"bytes"] = @(MAX(totalBytesWritten, (int64_t)0));
        record[@"phase"] = @"running";
        if (llabs(totalBytesWritten - old.longLongValue) >= 1024 * 1024 ||
            (totalBytesExpectedToWrite > 0 && totalBytesWritten >= totalBytesExpectedToWrite)) {
            [self saveRecords];
        }
    }
}

- (void)URLSession:(NSURLSession *)session
          downloadTask:(NSURLSessionDownloadTask *)downloadTask
 didFinishDownloadingToURL:(NSURL *)location {
    (void)session;
    @synchronized (self) {
        NSMutableDictionary *record = [self recordForTask:downloadTask];
        if (record == nil) {
            return;
        }
        NSString *transfer = record[@"transfer"];
        NSHTTPURLResponse *response = [downloadTask.response isKindOfClass:NSHTTPURLResponse.class]
            ? (NSHTTPURLResponse *)downloadTask.response : nil;
        NSString *mime = ASMRString(response.MIMEType).lowercaseString;
        BOOL badResponse = response == nil || response.statusCode != 200 ||
            [mime containsString:@"json"] || [mime containsString:@"html"];
        if (badResponse) {
            record[@"phase"] = @"failed";
            record[@"error_kind"] = @"response";
            record[@"message"] = response != nil && response.statusCode != 200
                ? [NSString stringWithFormat:@"网盘下载地址无效（HTTP %ld）", (long)response.statusCode]
                : @"网盘返回了网页或错误信息，下载地址可能已失效";
            [self saveRecords];
            return;
        }
        NSFileManager *manager = [NSFileManager defaultManager];
        NSURL *destination = [[self root] URLByAppendingPathComponent:
                              [transfer stringByAppendingString:@".zip"]];
        [manager createDirectoryAtURL:self.root withIntermediateDirectories:YES attributes:nil error:nil];
        [manager removeItemAtURL:destination error:nil];
        NSError *moveError = nil;
        if (![manager moveItemAtURL:location toURL:destination error:&moveError]) {
            record[@"phase"] = @"failed";
            record[@"error_kind"] = @"storage";
            record[@"message"] = moveError.localizedDescription ?: @"无法保存下载的文件";
            [self saveRecords];
            return;
        }
        NSDictionary *attributes = [manager attributesOfItemAtPath:destination.path error:nil];
        unsigned long long size = [attributes[NSFileSize] unsignedLongLongValue];
        unsigned long long expected = [record[@"expected"] unsignedLongLongValue];
        if ((expected > 0 && size != expected) || !ASMRLooksLikeZIP(destination)) {
            [manager removeItemAtURL:destination error:nil];
            record[@"phase"] = @"failed";
            record[@"error_kind"] = @"archive";
            record[@"message"] = expected > 0 && size != expected
                ? @"下载文件不完整，请重新下载"
                : @"下载内容不是有效的成品压缩包";
            [self saveRecords];
            return;
        }
        record[@"phase"] = @"completed";
        record[@"total"] = @(size);
        record[@"bytes"] = @(size);
        record[@"expected"] = @(size);
        record[@"error_kind"] = @"";
        record[@"message"] = @"下载完成，等待导入音乐库";
        [self saveRecords];
    }
    [self notifyRust];
}

- (void)URLSession:(NSURLSession *)session
              task:(NSURLSessionTask *)task
didCompleteWithError:(NSError *)error {
    (void)session;
    @synchronized (self) {
        NSMutableDictionary *record = [self recordForTask:task];
        if (record == nil || [record[@"phase"] isEqual:@"completed"]) {
            return;
        }
        if (error != nil) {
            record[@"phase"] = @"failed";
            record[@"error_kind"] = @"network";
            record[@"message"] = error.code == NSURLErrorNotConnectedToInternet
                ? @"网络不可用，下载已暂停；请重新下载"
                : [NSString stringWithFormat:@"后台下载失败：%@", error.localizedDescription];
        } else if (![record[@"phase"] isEqual:@"failed"]) {
            record[@"phase"] = @"failed";
            record[@"error_kind"] = @"network";
            record[@"message"] = @"后台下载没有返回完整文件";
        }
        [self saveRecords];
    }
    [self notifyRust];
}

- (void)URLSessionDidFinishEventsForBackgroundURLSession:(NSURLSession *)session {
    (void)session;
    id completion = nil;
    @synchronized (self) {
        completion = self.completionHandlers[ASMRService];
        [self.completionHandlers removeObjectForKey:ASMRService];
    }
    if (completion != nil) {
        ASMRCallOnMain(^{
            void (^handler)(void) = completion;
            handler();
        });
    }
}

@end

static ASMRDownloadCoordinator *ASMRCoordinator(void) {
    static dispatch_once_t once;
    dispatch_once(&once, ^{
        ASMRShared = [[ASMRDownloadCoordinator alloc] init];
    });
    return ASMRShared;
}

void asmr_bg_set_callback(ASMRWakeCallback callback) {
    ASMRWake = callback;
}

void asmr_bg_init(void) {
    ASMRDownloadCoordinator *coordinator = ASMRCoordinator();
    ASMRCallOnMain(^{ [coordinator start]; });
}

int asmr_bg_start(const char *transferText, const char *jobText, const char *urlText,
                  const char *agentText, uint64_t expected, int allowCellular,
                  char *error, size_t errorLength) {
    NSString *transfer = [NSString stringWithUTF8String:transferText ?: ""];
    NSString *job = [NSString stringWithUTF8String:jobText ?: ""];
    NSURL *url = [NSURL URLWithString:[NSString stringWithUTF8String:urlText ?: ""]];
    if (transfer.length == 0 || job.length == 0 ||
        (![@"http" isEqual:url.scheme.lowercaseString] &&
         ![@"https" isEqual:url.scheme.lowercaseString])) {
        ASMRSetError(error, errorLength, @"下载地址或任务编号无效");
        return 1;
    }
    ASMRDownloadCoordinator *coordinator = ASMRCoordinator();
    [coordinator start];
    @synchronized (coordinator) {
        for (NSDictionary *record in coordinator.records.allValues) {
            if (![record[@"final"] boolValue] &&
                ([record[@"phase"] isEqual:@"running"] || [record[@"phase"] isEqual:@"preparing"])) {
                ASMRSetError(error, errorLength, @"已有一个后台下载正在进行");
                return 2;
            }
        }
        NSMutableURLRequest *request = [NSMutableURLRequest requestWithURL:url];
        request.timeoutInterval = 7 * 24 * 60 * 60;
        NSString *agent = [NSString stringWithUTF8String:agentText ?: ""];
        [request setValue:agent.length > 0 ? agent : @"pan.baidu.com" forHTTPHeaderField:@"User-Agent"];
        [request setValue:@"https://pan.baidu.com/" forHTTPHeaderField:@"Referer"];
        request.allowsCellularAccess = allowCellular != 0;
        request.allowsExpensiveNetworkAccess = allowCellular != 0;
        request.allowsConstrainedNetworkAccess = allowCellular != 0;
        NSURLSessionDownloadTask *task = [coordinator.session downloadTaskWithRequest:request];
        task.taskDescription = ASMREncodeTaskDescription(transfer, job, allowCellular != 0);
        NSMutableDictionary *record = [@{
            @"transfer": transfer,
            @"job": job,
            @"task": @(task.taskIdentifier),
            @"allow_cellular": @(allowCellular != 0),
            @"phase": @"running",
            @"bytes": @0,
            @"expected": @(expected),
            @"message": allowCellular ? @"正在从百度网盘后台下载" : @"正在通过 Wi‑Fi 后台下载；离开 Wi‑Fi 时会暂停",
            @"error_kind": @"",
            @"created": @([NSDate date].timeIntervalSince1970),
            @"final": @NO,
        } mutableCopy];
        coordinator.records[transfer] = record;
        [coordinator saveRecords];
        [task resume];
    }
    [coordinator notifyRust];
    return 0;
}

static NSDictionary *ASMRCleanRecord(NSDictionary *record) {
    NSMutableDictionary *clean = [NSMutableDictionary new];
    for (NSString *key in @[@"transfer", @"job", @"phase", @"bytes", @"expected",
                           @"total", @"allow_cellular", @"message", @"error_kind"]) {
        if (record[key] != nil) {
            clean[key] = record[key];
        }
    }
    return clean;
}

char *asmr_bg_snapshot(void) {
    ASMRDownloadCoordinator *coordinator = ASMRCoordinator();
    NSArray *records = nil;
    @synchronized (coordinator) {
        NSMutableArray *values = [NSMutableArray arrayWithCapacity:coordinator.records.count];
        for (NSDictionary *record in coordinator.records.allValues) {
            [values addObject:ASMRCleanRecord(record)];
        }
        records = values;
    }
    NSData *data = [NSJSONSerialization dataWithJSONObject:records options:0 error:nil];
    NSString *json = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    return ASMRCopyString(json ?: @"[]");
}

int asmr_bg_remove(const char *transferText) {
    NSString *transfer = [NSString stringWithUTF8String:transferText ?: ""];
    ASMRDownloadCoordinator *coordinator = ASMRCoordinator();
    NSURL *file = [[coordinator root] URLByAppendingPathComponent:
                   [transfer stringByAppendingString:@".zip"]];
    @synchronized (coordinator) {
        NSMutableDictionary *record = coordinator.records[transfer];
        if (record != nil && [record[@"phase"] isEqual:@"running"]) {
            return 1;
        }
        if (transfer.length > 0) {
            [[NSFileManager defaultManager] removeItemAtURL:file error:nil];
            [coordinator.records removeObjectForKey:transfer];
            [coordinator saveRecords];
        }
    }
    return 0;
}

void asmr_bg_free(char *text) {
    free(text);
}

uint64_t asmr_bg_begin_processing(void) {
    __block UIBackgroundTaskIdentifier identifier = UIBackgroundTaskInvalid;
    void (^begin)(void) = ^{
        identifier = [UIApplication.sharedApplication
            beginBackgroundTaskWithName:@"ASMR zip import"
            expirationHandler:^{
                if (identifier != UIBackgroundTaskInvalid) {
                    [UIApplication.sharedApplication endBackgroundTask:identifier];
                    identifier = UIBackgroundTaskInvalid;
                }
            }];
    };
    if (NSThread.isMainThread) {
        begin();
    } else {
        dispatch_sync(dispatch_get_main_queue(), begin);
    }
    return (uint64_t)identifier;
}

void asmr_bg_end_processing(uint64_t value) {
    UIBackgroundTaskIdentifier identifier = (UIBackgroundTaskIdentifier)value;
    if (identifier == UIBackgroundTaskInvalid) {
        return;
    }
    ASMRCallOnMain(^{
        [UIApplication.sharedApplication endBackgroundTask:identifier];
    });
}

static NSMutableDictionary *ASMRKeychainQuery(NSString *job) {
    return [@{
        (__bridge id)kSecClass: (__bridge id)kSecClassGenericPassword,
        (__bridge id)kSecAttrService: ASMRKeychainService,
        (__bridge id)kSecAttrAccount: job,
    } mutableCopy];
}

int asmr_bg_keychain_set(const char *jobText, const char *valueText,
                         char *error, size_t errorLength) {
    NSString *job = [NSString stringWithUTF8String:jobText ?: ""];
    NSString *value = [NSString stringWithUTF8String:valueText ?: ""];
    if (job.length == 0 || value.length == 0) {
        ASMRSetError(error, errorLength, @"凭证为空");
        return 1;
    }
    NSMutableDictionary *query = ASMRKeychainQuery(job);
    SecItemDelete((__bridge CFDictionaryRef)query);
    query[(__bridge id)kSecValueData] = [value dataUsingEncoding:NSUTF8StringEncoding];
    query[(__bridge id)kSecAttrAccessible] =
        (__bridge id)kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly;
    OSStatus status = SecItemAdd((__bridge CFDictionaryRef)query, NULL);
    if (status != errSecSuccess) {
        ASMRSetError(error, errorLength, [NSString stringWithFormat:@"无法保存百度凭证（%d）", (int)status]);
        return 2;
    }
    return 0;
}

char *asmr_bg_keychain_get(const char *jobText) {
    NSString *job = [NSString stringWithUTF8String:jobText ?: ""];
    if (job.length == 0) {
        return ASMRCopyString(@"");
    }
    NSMutableDictionary *query = ASMRKeychainQuery(job);
    query[(__bridge id)kSecReturnData] = @YES;
    query[(__bridge id)kSecMatchLimit] = (__bridge id)kSecMatchLimitOne;
    CFTypeRef result = NULL;
    OSStatus status = SecItemCopyMatching((__bridge CFDictionaryRef)query, &result);
    if (status != errSecSuccess || result == NULL) {
        return ASMRCopyString(@"");
    }
    NSData *data = (__bridge_transfer NSData *)result;
    NSString *value = [[NSString alloc] initWithData:data encoding:NSUTF8StringEncoding];
    return ASMRCopyString(value);
}

void asmr_bg_keychain_remove(const char *jobText) {
    NSString *job = [NSString stringWithUTF8String:jobText ?: ""];
    if (job.length > 0) {
        NSMutableDictionary *query = ASMRKeychainQuery(job);
        SecItemDelete((__bridge CFDictionaryRef)query);
    }
}
