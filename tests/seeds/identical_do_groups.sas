data groups;
  set sashelp.class;
  if age < 13 then do;
    agegr1n = 1;
    agegr1 = "CHILD";
  end;
  else do; /*@identical_branches*/
    AGEGR1N = 1;
    agegr1  = "CHILD";
  end;
run;
