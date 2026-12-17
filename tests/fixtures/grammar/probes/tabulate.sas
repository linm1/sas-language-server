proc tabulate data=a; class s r; var x; table s*r all, x*(mean*f=8.2 n) / box="x"; run;
