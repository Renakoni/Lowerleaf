# Start the normal converter before XeLaTeX. Send data only when latexmk
# requests the completed XDV. Unused or failed output stays in a private dir.
my ($ll_pipe, $ll_xdv, $ll_pdf, $ll_stage, $ll_dir);

# If TeX fails there will be no input. Do not report the resulting converter
# EOF as a second error. Replay diagnostics only for a successful conversion.
sub ll_open_xdv {
    open my $saved, '>&', \*STDERR or return;
    my $ok = eval {
        open(STDERR,'>:raw',"$ll_stage.log") &&
        open($ll_pipe,'|-','xdvipdfmx','-E','-o',$ll_stage) && binmode($ll_pipe);
    };
    open STDERR, '>&', $saved or die "Cannot restore stderr: $!";
    undef $ll_pipe unless $ok;
}

END {
    local $?;
    close $ll_pipe if defined $ll_pipe;
    if (defined $ll_stage) {
        unlink "$ll_stage.log", $ll_stage;
        rmdir $ll_dir;
    }
}

sub ll_write_xdv {
    my ($file, $stream) = @_;
    open my $in, '<:raw', $file or return 0;
    my $bytes = -s $in;
    return 0 unless $bytes >= 40 && seek($in, -32, 2);
    my $tail;
    return 0 unless read($in, $tail, 32) == 32 && $tail =~ /\xf9(.{4})\x07\xdf{4,}\z/s;
    my $post = unpack('N',$1);
    return 0 unless $post + 29 < $bytes && seek($in,$post,0) && getc($in) eq "\xf8";
    return 0 unless seek($in,0,0);
    while (read($in, my $buf, 65536)) {
        print {$stream} $buf or return 0;
        $bytes -= length($buf);
    }
    return $bytes == 0;
}

sub ll_finish_xdv {
    my @cmd = @_;
    if (defined $ll_pipe) {
        local $SIG{PIPE} = 'IGNORE';
        my $out = $ll_pipe;
        undef $ll_pipe;
        my $ok = @cmd == 5 && $cmd[0] eq 'xdvipdfmx' && $cmd[1] eq '-E' && $cmd[2] eq '-o'
              && $cmd[3] eq $ll_pdf && $cmd[4] eq $ll_xdv && ll_write_xdv($ll_xdv,$out);
        my $closed = close $out;
        if ($ok && $closed && -s $ll_stage && rename($ll_stage,$cmd[3])) {
            if (open my $log, '<:raw', "$ll_stage.log") {
                while (<$log>) {
                    s/\Q$ll_stage\E/$ll_pdf/g;
                    print STDERR $_;
                }
            }
            return 0;
        }
    }
    return system(@cmd);
}

if (defined &add_hook && $xdvipdfmx eq 'xdvipdfmx -E -o %D %O %S') {
    add_hook('before_xlatex', sub {
        my %info = @_;
        return 0 if defined $ll_stage || ($info{rule} // '') ne 'xelatex'
                 || ($info{dest} // '') !~ m{\A\.lowerleaf/[A-Za-z0-9_. ()+\x80-\xff-]+\.xdv\z};
        $ll_xdv = $info{dest};
        $ll_pdf = $ll_xdv =~ s/\.xdv\z/.pdf/r;
        # Preserve the two path strings hashed together by pdffont.c.
        # Reading stdin omits the first name, so prepend it to the second.
        $ll_dir = "$ll_xdv.lowerleaf";
        return 0 unless mkdir $ll_dir;
        $ll_stage = $ll_xdv . $ll_pdf;
        ll_open_xdv();
        return 0;
    });
    $xdvipdfmx = "internal ll_finish_xdv $xdvipdfmx";
}
