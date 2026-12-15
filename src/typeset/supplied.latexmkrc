# An explicit \input of an author's .bbl can leave \bibstyle without
# \bibdata. Do not turn that input into a failing BibTeX job.
if (defined &add_hook && $main::bibtex_use == 1) {
    # The saved rule database can schedule BibTeX before the first pass.
    $main::bibtex_use = 0;
    add_hook('after_xlatex', sub {
        my %info = @_;
        $main::bibtex_use = 1;
        my $base = $info{root_name} // '';
        return 0 unless $base =~ /\A[\w.-]+\z/;
        my $path = ".lowerleaf/$base.aux";
        return 0 unless ($info{aux_main} // '') eq $path && -f $path && -s $path < 2_097_152;
        open my $fh, '<:raw', $path or return 0;
        my $aux = do { local $/; <$fh> };
        close $fh;
        return 0 unless $aux && $aux =~ /^\\bibcite\{/m && $aux !~ /\\(?:bibdata|\@input)/;
        open my $fls, '<:raw', $info{fls_file} or return 0;
        my $read = 0;
        while (my $line = <$fls>) {
            return 0 if $line =~ /(?:\.bcf|\/biblatex\.sty)\r?$/i;
            next unless $line =~ /\.bbl\r?$/i;
            return 0 unless $line =~ m{^INPUT (?:\./)?\Q$base\E\.bbl\r?$};
            $read = 1;
        }
        close $fls;
        $main::bibtex_use = 0 if $read;
        return 0;
    });
}
