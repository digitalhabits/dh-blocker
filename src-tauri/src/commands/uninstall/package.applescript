use framework "Foundation"
use scripting additions

on run argv
    set bundlePath to "/Applications/Digital Habits Blocker.app"
    set invokingUid to item 1 of argv
    set cleanupScript to "__PACKAGE_CLEANUP__"
    set cleanupCommand to "/bin/bash -c " & quoted form of cleanupScript & " package-cleanup "
    set promptText to "Digital Habits: Blocker needs to remove its shared launch-at-login item."

    -- Request approval before moving the bundle. The fixed command only checks
    -- the installation at this point. Within this script macOS reuses approval
    -- for the second invocation, which runs after Trash succeeds.
    do shell script (cleanupCommand & "preflight " & quoted form of invokingUid) with administrator privileges with prompt promptText

    set fileManager to current application's NSFileManager's defaultManager()
    set bundleUrl to current application's NSURL's fileURLWithPath:bundlePath isDirectory:true
    set {moved, trashUrl, trashError} to fileManager's trashItemAtURL:bundleUrl resultingItemURL:(reference) |error|:(reference)
    if not moved then
        try
            set bundleAlias to POSIX file bundlePath as alias
            tell application "Finder" to set trashedItem to delete bundleAlias
            set trashPath to POSIX path of (trashedItem as alias)
            set trashUrl to current application's NSURL's fileURLWithPath:trashPath isDirectory:true
        on error finderError
            error "could not move the app to Trash: " & (trashError's localizedDescription() as text) & linefeed & "Finder: " & finderError
        end try
    end if

    try
        return do shell script (cleanupCommand & "commit " & quoted form of invokingUid) with administrator privileges with prompt promptText
    on error cleanupError
        -- NSFileManager refuses to overwrite an item at bundleUrl if another
        -- installer has already replaced the app.
        set {restored, restoreError} to fileManager's moveItemAtURL:trashUrl toURL:bundleUrl |error|:(reference)
        if not restored then
            error cleanupError & linefeed & "Could not restore the app from Trash: " & (restoreError's localizedDescription() as text)
        end if
        error cleanupError
    end try
end run
