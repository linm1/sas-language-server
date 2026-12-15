/*****************************************************************************
* Macro    : m_dtc2dt
* Purpose  : Convert an ISO 8601 character date to a SAS date inside a DATA step
* Params   : dtc = character date variable
*            dt  = numeric date variable to create
*            flg = optional imputation flag variable (day or month imputed)
*****************************************************************************/

%macro m_dtc2dt(dtc=, dt=, flg=);
  if length(&dtc) >= 10 then &dt = input(substr(&dtc, 1, 10), ?? yymmdd10.);
  %if %length(&flg) > 0 %then %do;
    else if length(&dtc) = 7 then do;
      &dt = input(cats(&dtc, "-01"), ?? yymmdd10.);
      &flg = "D";
    end;
    else if length(&dtc) = 4 then do;
      &dt = input(cats(&dtc, "-01-01"), ?? yymmdd10.);
      &flg = "M";
    end;
  %end;
  format &dt date9.;
%mend m_dtc2dt;
