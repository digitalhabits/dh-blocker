#!/usr/bin/perl
use strict;
use warnings;
use Fcntl qw(LOCK_EX O_CREAT O_RDWR);

# PackageKit invokes preinstall and postinstall in separate processes.
# Keep the claim between them, using the transaction's temporary script
# directory as a marker. PackageKit removes that directory on cleanup,
# so a failed installation does not block a later retry indefinitely.
my ($action, $edition, $transaction, $root, $users, $state) = @ARGV;
die "Invalid installer arguments\n" unless $edition eq "regular" || $edition eq "classroom";

sysopen(my $lock, "$state.lock", O_RDWR | O_CREAT, 0600) or die "Cannot open installer lock: $!\n";
flock($lock, LOCK_EX) or die "Cannot acquire installer lock: $!\n";

my $claim_path = "$state.transaction";
my $claim = readlink($claim_path);
if ($action eq "release") {
    unlink($claim_path) or die "Cannot release installer claim: $!\n"
        if defined($claim) && $claim eq $transaction;
    exit 0;
}
die "Invalid installer action\n" unless $action eq "acquire";

if (defined($claim)) {
    die "Another Blocker installation is running. Try again when it finishes.\n" if -d $claim;
    unlink($claim_path) or die "Cannot clear completed installer claim: $!\n";
}

my @regular = ("Digital Habits Blocker", "ReDD Blocker", "ReDD Block", "Fristed");
my @opposite = $edition eq "classroom" ? @regular : ("Blocker Classroom");
my $this_name = $edition eq "classroom" ? "Blocker Classroom" : $regular[0];
my $other_name = $edition eq "classroom" ? $regular[0] : "Blocker Classroom";

my @application_dirs = ("$root/Applications");
if (opendir(my $homes, $users)) {
    push @application_dirs, map { "$users/$_/Applications" }
        grep { $_ ne "." && $_ ne ".." } readdir($homes);
    closedir($homes);
}
for my $directory (@application_dirs) {
    for my $name (@opposite) {
        my $bundle = "$directory/$name.app";
        die "Uninstall $other_name before installing $this_name.\n" if -e $bundle || -l $bundle;
    }
}

symlink($transaction, $claim_path) or die "Cannot claim installer lock: $!\n";
