data flags;
  set sashelp.class;
  if sex = "F" then female = 1;
  else female = 1; /*@identical_branches*/
run;
