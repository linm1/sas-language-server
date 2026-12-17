data test;
  if 0 then a = 'No';
  a = 'Yes'; /*@first_assignment_truncation*/
run;
