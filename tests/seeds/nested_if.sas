%let a = 1;
%if &a = 1 %then %do;
  %if &a > 0 %then %do; /*@nested_open_if*/
    %put NOTE: nested;
  %end;
%end;
