/*****************************************************************************
* Macro    : m_count
* Purpose  : Count distinct subjects and store the result in a macro variable
* Params   : data  = input data set
*            var   = variable to count
*            mvar  = name of the global macro variable to create
*            where = subsetting condition
*****************************************************************************/

%macro m_count(data=, var=usubjid, mvar=nobs, where=1);
  %global &mvar;
  %let &mvar = 0;

  proc sql noprint;
    select count(distinct &var)
      into :&mvar trimmed
      from &data
      where &where;
  quit;

  %put NOTE: M_COUNT &mvar = &&&mvar;
%mend m_count;
