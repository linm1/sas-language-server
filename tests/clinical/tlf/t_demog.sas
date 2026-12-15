/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_demog.sas
* Purpose  : Table 14.1.1 Demographics and baseline characteristics (ITT)
* Input    : adam.adsl
* Output   : t_14_1_1.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_count.sas";
%include "macros/m_freq_table.sas";
%include "macros/m_desc.sas";
%include "macros/m_util.sas";

data adsl;
  set adam.adsl;
  where ittfl = "Y";
  trtn = trt01pn;
  format sex $sexf.;
run;

%m_trtmeta(data=adsl, trtvar=trtn, prefix=bign);

%m_desc(data=adsl, var=age, trtvar=trtn, out=r_age,
        label=Age (years), order=1, dec=0);
%m_freq_table(data=adsl, var=agegr1, trtvar=trtn, out=r_agegr,
              label=Age group, order=2);
%m_freq_table(data=adsl, var=sex, trtvar=trtn, out=r_sex,
              label=Sex, order=3);
%m_freq_table(data=adsl, var=race, trtvar=trtn, out=r_race,
              label=Race, order=4);
%m_desc(data=adsl, var=weightbl, trtvar=trtn, out=r_wt,
        label=Weight (kg), order=5, dec=1);
%m_desc(data=adsl, var=bmibl, trtvar=trtn, out=r_bmi,
        label=BMI (kg/m2), order=6, dec=1);

data final;
  length grplabel rowlabel $60;
  set r_age r_agegr r_sex r_race r_wt r_bmi;
  if missing(ord) then ord = 1;
  page = ceil(grpord / 3);
run;

proc sort data=final;
  by page grpord ord rowlabel;
run;

ods escapechar = "^";
options orientation=landscape;
ods rtf file="&outpath/t_14_1_1.rtf" style=journal bodytitle;

title1 j=l "Study &studyid" j=r "Page ^{thispage} of ^{lastpage}";
title2 j=c "Table 14.1.1";
title3 j=c "Demographics and Baseline Characteristics";
title4 j=c "Intent-To-Treat Population";
footnote1 j=l "Percentages use the number of subjects per arm as denominator.";
footnote2 j=l "Data cutoff: &cutdtc";

proc report data=final nowd split="|" missing
     style(report)={width=100% cellpadding=2pt}
     style(header)={just=c};
  column page grpord grplabel ord rowlabel col1 col2 col3;
  define page     / order order=internal noprint;
  define grpord   / order order=internal noprint;
  define grplabel / order "Characteristic" style(column)={cellwidth=25%};
  define ord      / order order=internal noprint;
  define rowlabel / display "Statistic" style(column)={cellwidth=25%};
  define col1     / display "&trt1|(N=&bign1)" style(column)={just=c};
  define col2     / display "&trt2|(N=&bign2)" style(column)={just=c};
  define col3     / display "&trt3|(N=&bign3)" style(column)={just=c};

  break after page / page;

  compute before grpord;
    line " ";
  endcomp;

  compute rowlabel;
    if rowlabel = "n" then call define(_col_, "style", "style={indent=10pt}");
  endcomp;
run;

ods rtf close;
title;
footnote;
