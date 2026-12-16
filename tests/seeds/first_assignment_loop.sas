data visits;
  do visitnum = 1 to 3;
    visit = "DAY 1";
    if visitnum = 3 then VISIT = "END OF STUDY"; /*@first_assignment_truncation*/
    output;
  end;
run;
