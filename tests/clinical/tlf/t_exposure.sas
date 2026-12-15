/*****************************************************************************
* Study    : XYZ-101
* Program  : tlf/t_exposure.sas
* Purpose  : Table 14.1.4 Extent of exposure
* Input    : adam.adex adam.adsl
* Output   : t_14_1_4.rtf
*****************************************************************************/

%include "setup.sas";
%include "macros/m_desc.sas";
%include "macros/m_util.sas";

%m_trtmeta(data=adam.adsl, trtvar=trt01an, prefix=ne, where=%str(saffl = "Y"));

/* One descriptive block per exposure parameter */
%macro expblock(paramcd=, label=, order=, dec=0);
  data sub;
    set adam.adex;
    where paramcd = "&paramcd";
  run;

  %m_desc(data=sub, var=aval, trtvar=trt01an, out=blk&order,
          label=&label, order=&order, dec=&dec);
%mend expblock;

%expblock(paramcd=TRTDUR, label=Treatment duration (days), order=1);
%expblock(paramcd=CUMDOSE, label=Cumulative dose (mg), order=2);
%expblock(paramcd=DOSINT, label=Dose intensity (%), order=3, dec=1);
%expblock(paramcd=NADJ, label=Dose adjustments, order=4);

data final;
  set blk1-blk4;
run;

proc sort data=final;
  by grpord ord;
run;

ods excel file="&outpath/t_14_1_4.xlsx" options(sheet_name="Exposure" embedded_titles="yes");
ods rtf file="&outpath/t_14_1_4.rtf" style=journal bodytitle;

title1 "Study &studyid";
title2 "Table 14.1.4 Extent of Exposure - Safety Population";

proc report data=final nowd split="|";
  column grpord grplabel ord rowlabel col1 col2 col3;
  define grpord   / order noprint order=internal;
  define grplabel / order "Parameter";
  define ord      / order noprint order=internal;
  define rowlabel / display "Statistic";
  define col1     / display "&trt1|(N=&ne1)";
  define col2     / display "&trt2|(N=&ne2)";
  define col3     / display "&trt3|(N=&ne3)";
run;

ods rtf close;
ods excel close;
title;
