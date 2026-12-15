/*****************************************************************************
* Macro    : m_freq_table
* Purpose  : n (%) of subjects by treatment for one categorical variable
* Params   : data   = subject level data set
*            var    = categorical variable
*            trtvar = numeric treatment variable
*            out    = output data set, one row per category
*            label  = row group label
*            order  = row group sort order
*****************************************************************************/

%macro m_freq_table(data=, var=, trtvar=trt01an, out=, label=, order=1);
  %local i;

  proc freq data=&data noprint;
    tables &trtvar * &var / missing out=_frq(keep=&trtvar &var count);
  run;

  proc sql noprint;
    create table _den as
      select &trtvar, count(distinct usubjid) as denom
      from &data
      group by &trtvar;

    create table _frq2 as
      select a.&trtvar, a.&var, a.count, b.denom
      from _frq as a
           left join _den as b
           on a.&trtvar = b.&trtvar
      order by a.&var, a.&trtvar;
  quit;

  data _frq3;
    length cell $20;
    set _frq2;
    if denom > 0 then cell = catx(" ", put(count, 4.), cats("(", put(100 * count / denom, 5.1), "%)"));
  run;

  proc transpose data=_frq3 out=_wide(drop=_name_) prefix=col;
    by &var;
    id &trtvar;
    var cell;
  run;

  data &out;
    length grplabel $60 rowlabel $60 col1-col&ntrt $20;
    set _wide;
    grplabel = "&label";
    rowlabel = strip(vvalue(&var));
    grpord = &order;
    array cols{*} col1-col&ntrt;
    do i = 1 to dim(cols);
      if missing(cols{i}) then cols{i} = "   0";
    end;
    keep grplabel rowlabel grpord col1-col&ntrt;
  run;

  proc datasets library=work nolist;
    delete _frq _frq2 _frq3 _den _wide;
  quit;
%mend m_freq_table;
