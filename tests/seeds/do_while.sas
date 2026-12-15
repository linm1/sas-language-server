%let i = 0;
%do %while (&i < 3); /*@open_iterative_do*/
  %let i = %eval(&i + 1);
%end;
