data agegroups;
  age = 70;
  if age < 65 then agegr1 = "<65";
  else agegr1 = ">=65"; /*@first_assignment_truncation*/
  output;
run;
