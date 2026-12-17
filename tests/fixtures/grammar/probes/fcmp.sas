proc fcmp outlib=work.f.p; function dbl(x); return(x*2); endsub; subroutine s(a, b); outargs b; b = a + 1; endsub; run;
