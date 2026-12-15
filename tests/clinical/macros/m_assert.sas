/*****************************************************************************
* Macro    : m_assert_unique
* Purpose  : Write a log note when a data set has duplicate keys
*****************************************************************************/

%macro m_assert_unique(data=, by=, label=);
  %local ndup last;
  %let ndup = 0;
  %let last = %scan(&by, -1, %str( ));

  proc sort data=&data out=_uniq;
    by &by;
  run;

  data _null_;
    set _uniq end=eof;
    by &by;
    if not (first.&last and last.&last) then ndup + 1;
    if eof then call symputx("ndup", ndup);
  run;

  %if &ndup > 0 %then %do;
    %put NOTE: &label has &ndup records with duplicate keys (&by).;
  %end;
  %else %do;
    %put NOTE: &label keys are unique (&by).;
  %end;
%mend m_assert_unique;
