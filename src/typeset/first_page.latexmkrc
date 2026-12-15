# Publish a private copy while latexmk continues building the document.
# Only the final pass supplies editable coordinates.
if (defined &add_hook) {
    my $passes = 0;
    my $pending;
    add_hook('after_xlatex', sub {
        my $pdf = $ENV{'LOWERLEAF_PASS_PDF'};
        my $prefix = $ENV{'LOWERLEAF_COVER'};
        return 0 if ++$passes > 2 || !-s $pdf || ($passes == 2 && !defined $pending);
        # Some classes resolve affiliations and contact lines from the
        # previous aux file without any undefined-reference warning.
        (my $aux = $pdf) =~ s/\.pdf$/.aux/i or return 0;
        return 0 unless -f $aux && -s $aux <= 2*1024*1024;
        open my $records, '<:raw', $aux or return 0;
        my $labels = join '', grep { /^\\(?:Newlabel|emailauthor|urlauthor|newlabel|citation)\s*\{/ } <$records>;
        close $records;
        if ($passes == 1 && $labels =~ /^\\(?:Newlabel|emailauthor|urlauthor)\s*\{/m) {
            $pending = $labels;
            return 0;
        }
        return 0 if $passes == 2 && $labels ne $pending;
        # Suppress unresolved citations, references and lists before first shipout.
        (my $log = $pdf) =~ s/\.pdf$/.log/i or return 0;
        open my $in, '<:raw', $log or return 0;
        my $page = 0;
        while (my $line = <$in>) {
            return 0 if $line =~ /No file .+\.(?:toc|lof|lot)\.|Warning: (?:Citation|Reference) /;
            if ($line =~ /\[\s*-?\d+(?:\s|\{|\]|<|$)/) {
                $page = 1;
                last;
            }
        }
        close $in;
        return 0 unless $page;
        # Measure and draw the same page while latexmk continues.
        if (File::Copy::copy($pdf, "$prefix-part.pdf")) {
            rename "$prefix-part.pdf", "$prefix.pdf";
        }
        return 0;
    });
}
