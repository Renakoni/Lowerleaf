# Rasterize the first closed PDF before latexmk starts resolving citations.
# Only the final pass supplies editable coordinates.
if (defined &add_hook) {
    my $passes = 0;
    add_hook('after_xlatex', sub {
        my $pdf = $ENV{'LOWERLEAF_PASS_PDF'};
        my $prefix = $ENV{'LOWERLEAF_COVER'};
        return 0 if ++$passes != 1 || !-s $pdf;
        if (system('pdftoppm', '-f', '1', '-l', '1', '-scale-to', '1200',
                   '-singlefile', '-png', $pdf, "$prefix-part") == 0) {
            rename "$prefix-part.png", "$prefix.png";
        }
        return 0;
    });
}
