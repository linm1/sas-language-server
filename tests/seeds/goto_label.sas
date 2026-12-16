data a;
  set sashelp.class;
  if age > 12 then goto older; /*@goto_missing_label*/
  group = 1;
  output;
  return;
oldr:
  group = 2;
  output;
run;
