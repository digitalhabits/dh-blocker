use framework "Foundation"
use scripting additions

on run argv
    set invokingUid to item 1 of argv
    set cleanupScript to "__PACKAGE_CLEANUP__"
    set cleanupCommand to "/bin/bash -c " & quoted form of cleanupScript & " package-cleanup "
    set promptText to "Digital Habits: Blocker needs to remove the app and its shared launch-at-login item."

    -- One privileged step takes the app out of /Applications and removes the
    -- shared job, or restores the app and fails. See package-cleanup.sh.
    set cleanupOutput to do shell script (cleanupCommand & quoted form of invokingUid) with administrator privileges with prompt promptText without altering line endings
    set stagePath to paragraph 1 of cleanupOutput

    -- The app is uninstalled from here on, so problems are warnings only.
    set fileManager to current application's NSFileManager's defaultManager()
    set stageUrl to current application's NSURL's fileURLWithPath:stagePath isDirectory:true
    set bundleUrl to stageUrl's URLByAppendingPathComponent:"Digital Habits Blocker.app" isDirectory:true
    set {moved, trashError} to fileManager's trashItemAtURL:bundleUrl resultingItemURL:(missing value) |error|:(reference)
    if not moved then
        set cleanupOutput to cleanupOutput & linefeed & "Deleted the app because it could not be moved to Trash: " & (trashError's localizedDescription() as text)
    end if
    set {removed, removeError} to fileManager's removeItemAtURL:stageUrl |error|:(reference)
    if not removed then
        set cleanupOutput to cleanupOutput & linefeed & "Could not remove " & stagePath & ": " & (removeError's localizedDescription() as text)
    end if
    return cleanupOutput
end run
