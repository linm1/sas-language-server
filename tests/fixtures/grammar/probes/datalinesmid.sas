data a; infile datalines dsd dlm="," truncover firstobs=2; input a b :$8.; datalines;
1,x
;
run;
