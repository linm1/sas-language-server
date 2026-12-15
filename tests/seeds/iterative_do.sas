%let n = 3;
%do i = 1 %to &n; /*@open_iterative_do*/
  %put NOTE: &i;
%end;
