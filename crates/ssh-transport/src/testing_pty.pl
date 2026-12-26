# Runs a command in a pseudo-terminal and connects it to stdin and stdout.
# Used by the test server on Windows, with the Perl and bash of Git for Windows.
use strict;
use POSIX qw(setsid);
open(my $master, '+<', '/dev/ptmx') or die "ptmx: $!";
# Cygwin numbers the open side 128:N, where N is the terminal's own number.
my $slave = '/dev/pty' . ((stat $master)[1] & 0xffff);
my $shell = fork() // die "fork: $!";
if (!$shell) {
    setsid();
    open(my $tty, '+<', $slave) or die "$slave: $!";
    ioctl($tty, 0x5402, pack('S4', $ENV{LINES} || 30, $ENV{COLUMNS} || 100, 0, 0));
    close($master);
    open(STDIN, '<&', $tty);
    open(STDOUT, '>&', $tty);
    open(STDERR, '>&', $tty);
    close($tty);
    exec @ARGV or die "exec: $!";
}
my $input = fork() // die "fork: $!";
if (!$input) {
    my $bytes;
    while (sysread(STDIN, $bytes, 4096)) { syswrite($master, $bytes); }
    kill 'HUP', -$shell;
    exit 0;
}
my ($status, $ended);
while (1) {
    if (!defined $status && waitpid($shell, POSIX::WNOHANG()) == $shell) { $status = $? >> 8; $ended = time; }
    my $ready = '';
    vec($ready, fileno($master), 1) = 1;
    my $some = select($ready, undef, undef, 0.03);
    if ($some > 0) {
        my $n = sysread($master, my $bytes, 4096);
        next if !defined $n && $!{EINTR};
        last if !$n;
        syswrite(STDOUT, $bytes);
        # A program left in the background may go on writing.
        last if defined $ended && time - $ended > 1;
    } elsif (defined $status) { last; }
}
if (!defined $status) { waitpid($shell, 0); $status = $? >> 8; }
kill 'KILL', $input;
POSIX::_exit($status);
