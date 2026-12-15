/*****************************************************************************
* Macro    : m_desc
* Purpose  : Descriptive statistics by treatment for one continuous variable
* Params   : data   = input data set
*            var    = analysis variable
*            trtvar = numeric treatment variable
*            out    = output data set, one row per statistic
*            label  = row group label
*            dec    = number of decimals of the raw value
*****************************************************************************/

%macro m_desc(data=, var=, trtvar=trt01an, out=, label=, order=1, dec=0);
  %local d1 d2;
  %let d1 = %eval(&dec + 1);
  %let d2 = %eval(&dec + 2);

  proc sort data=&data out=_desc_in;
    by &trtvar;
  run;

  proc means data=_desc_in noprint;
    by &trtvar;
    var &var;
    output out=_desc_stat n=_n mean=_mean std=_std median=_median min=_min max=_max;
  run;

  data _desc_fmt;
    length rowlabel $60 cell $20;
    set _desc_stat;
    ord = 1; rowlabel = "n";         cell = strip(put(_n, 8.));                              output;
    ord = 2; rowlabel = "Mean (SD)"; cell = catx(" ", strip(put(_mean, 8.&d1)),
                                            cats("(", put(_std, 8.&d2), ")"));               output;
    ord = 3; rowlabel = "Median";    cell = strip(put(_median, 8.&d1));                      output;
    ord = 4; rowlabel = "Min, Max";  cell = catx(", ", put(_min, 8.&dec), put(_max, 8.&dec)); output;
    keep &trtvar ord rowlabel cell;
  run;

  proc sort data=_desc_fmt;
    by ord rowlabel &trtvar;
  run;

  proc transpose data=_desc_fmt out=_desc_wide(drop=_name_) prefix=col;
    by ord rowlabel;
    id &trtvar;
    var cell;
  run;

  data &out;
    length grplabel $60 rowlabel $60 col1-col&ntrt $20;
    set _desc_wide;
    grplabel = "&label";
    grpord = &order;
    keep grplabel rowlabel grpord ord col1-col&ntrt;
  run;

  proc datasets library=work nolist;
    delete _desc_in _desc_stat _desc_fmt _desc_wide;
  quit;
%mend m_desc;
