proc sort data=sashelp.class out=c;
  by sex;
run;
data d;
  set c;
  if first.sex; /*@first_last_not_in_by*/
run;
