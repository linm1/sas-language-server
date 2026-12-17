data flags;
  flag = "N";
  set sashelp.class;
  if age > 13 then flag = "TEEN"; /*@first_assignment_truncation*/
run;
