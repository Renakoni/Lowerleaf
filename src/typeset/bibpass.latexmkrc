# logreq opens the old request to verify its signature before replacing it.
# On latexmk releases without biblatex_optimize, accept exactly one transition
# of the private internal request from pending to done. Keep every other input.
if (defined &add_hook && defined &rdb_one_file && defined &rdb_update1
    && defined &Digest::MD5::md5_hex && !defined $main::biblatex_optimize && exists $main::hooks{after_xlatex_analysis}) {
    add_hook('after_xlatex_analysis', sub {
        my %info = @_;
        my $file = $info{dest} // '';
        return 0 unless $file =~ s{\A(\.lowerleaf/[^/\\]+)\.(?:pdf|xdv)\z}{$1.run.xml};
        return 0 unless -f $file && !-l $file && -s $file < 262144;
        open my $xml, '<:raw', $file or return 0;
        my $prior = do { local $/; <$xml> };
        close $xml;
        return 0 unless $prior && $prior =~ /^<!-- logreq request file -->\r?$/m
            && $prior !~ /active="1"/
            && $prior =~ s{^  <internal package="biblatex" priority="9" active="0">(?=\r?$)}{  <internal package="biblatex" priority="9" active="1">}m;
        # A manuscript can read the request itself. Only accept the final
        # logreq signature check followed immediately by the matching output.
        open my $fls, '<:raw', $info{fls_file} or return 0;
        my ($reads, $own, $bib, $logreq, $previous) = (0, 0, 0, 0, '');
        while (my $line = <$fls>) {
            ++$reads if $line =~ m{^INPUT .*\.run\.xml\r?$}i;
            ++$own if $line =~ m{^OUTPUT (?:\./)?\Q$file\E\r?$}
                   && $previous =~ m{^INPUT (?:\./)?\Q$file\E\r?$};
            if ($line =~ m{^INPUT (?:.*/)?(?:biblatex|logreq)\.sty\r?$}i) {
                # A project can provide a replacement package with different behavior.
                return 0 unless $line =~ m{^INPUT (?:[a-z]:)?/.*/texmf-dist/tex/latex/(biblatex|logreq)/\1\.sty\r?$}i;
                if (lc($1) eq 'logreq') { $logreq = 1; } else { $bib = 1; }
            }
            $previous = $line;
        }
        close $fls;
        return 0 unless $reads == 1 && $own == 1 && $bib && $logreq;
        rdb_one_file($file, sub {
            return unless $main::Pmd5 && $$main::Pmd5 eq Digest::MD5::md5_hex($prior);
            rdb_update1();
        });
        return 0;
    });
}
