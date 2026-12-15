/*****************************************************************************
* Macro    : m_trtmeta, m_dropwork, m_nobs
* Purpose  : Small utilities shared by the TLF programs
*****************************************************************************/

/* Creates &prefix.n1 .. &prefix.n<k> with the number of subjects per arm */
%macro m_trtmeta(data=adam.adsl, trtvar=trt01an, prefix=bign, where=1);
  %local i k;

  proc sql noprint;
    create table _arms as
      select &trtvar as trtn, count(distinct usubjid) as nsubj
      from &data
      where &where
      group by &trtvar
      order by &trtvar;
  quit;

  data _null_;
    set _arms end=eof;
    call symputx(cats("&prefix", trtn), nsubj, "G");
    if eof then call symputx("k", _n_, "L");
  run;

  %do i = 1 %to &k;
    %put NOTE: M_TRTMETA arm &i has &&&prefix&i subjects.;
  %end;
%mend m_trtmeta;

/* Deletes the listed WORK data sets */
%macro m_dropwork(list=);
  %local i ds;
  %let i = 1;
  %do %while (%length(%scan(&list, &i, %str( ))) > 0);
    %let ds = %scan(&list, &i, %str( ));
    proc datasets library=work nolist;
      delete &ds;
    quit;
    %let i = %eval(&i + 1);
  %end;
%mend m_dropwork;

/* Number of observations of a data set in the global macro variable &mvar */
%macro m_nobs(data=, mvar=nrec);
  %global &mvar;

  data _null_;
    if 0 then set &data nobs=n;
    call symputx("&mvar", n, "G");
    stop;
  run;
%mend m_nobs;
