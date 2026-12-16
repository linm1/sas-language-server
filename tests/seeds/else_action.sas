%let a = 1;
%if &a = 1 %then %do;
  %put NOTE: one;
%end;
%else %put NOTE: other; /*@open_then_not_do*/
